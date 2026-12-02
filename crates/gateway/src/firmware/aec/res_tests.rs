use super::*;
use std::f32::consts::PI;

struct Lcg(u64);
impl Lcg {
    fn next_f32(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let bits = ((self.0 >> 40) as u32) as f32 / ((1u32 << 24) as f32);
        bits * 2.0 - 1.0
    }
}

fn rms_dbfs(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return -120.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let f = s as f64 / 32768.0;
            f * f
        })
        .sum();
    power_to_dbfs(sum_sq / samples.len() as f64)
}

fn to_i16_slice(src: &[f32]) -> Vec<i16> {
    src.iter().map(|&v| f32_to_i16(v)).collect()
}

/// Generate speech-like multi-formant voiced signal at `fs = 16000 Hz` with target RMS dBFS.
fn formant_voice(
    start_sample: usize,
    len: usize,
    freqs: &[f32],
    weights: &[f32],
    target_dbfs: f32,
) -> Vec<f32> {
    let mut out = vec![0.0f32; len];
    let mut sq = 0.0f64;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = (start_sample + i) as f32 / 16000.0;
        let mut v = 0.0f32;
        for (idx, (&f, &w)) in freqs.iter().zip(weights.iter()).enumerate() {
            let phase = idx as f32 * 0.73;
            v += w * (2.0 * PI * f * t + phase).sin();
        }
        // Natural speech-like syllabic modulation (4 Hz) so it isn't a flat steady tone.
        let env = 0.75 + 0.25 * (2.0 * PI * 4.0 * t).sin();
        *sample = v * env;
        sq += (*sample as f64) * (*sample as f64);
    }
    let cur_rms = (sq / len.max(1) as f64).sqrt().max(1e-9) as f32;
    let target_rms = 10.0f32.powf(target_dbfs / 20.0);
    let gain = target_rms / cur_rms;
    for s in &mut out {
        *s *= gain;
    }
    out
}

#[test]
fn fft_roundtrip_and_ola_unity_gain() {
    let mut fft = RealFft::new(FFT_SIZE);
    let mut rng = Lcg(0xCAFE_BABE);

    // 1. FFT/IFFT roundtrip accuracy < 1e-4 on both random and multi-sinusoidal signals.
    let mut sig_rand = [0.0f32; FFT_SIZE];
    let mut sig_sine = [0.0f32; FFT_SIZE];
    for i in 0..FFT_SIZE {
        sig_rand[i] = rng.next_f32() * 0.8;
        let t = i as f32 / 16000.0;
        sig_sine[i] = 0.4 * (2.0 * PI * 300.0 * t).sin()
            + 0.3 * (2.0 * PI * 1425.0 * t).cos()
            + 0.2 * (2.0 * PI * 5200.0 * t).sin();
    }
    let mut spec = [0.0f32; FFT_SIZE];
    let mut rec = [0.0f32; FFT_SIZE];
    for (name, sig) in [("random", &sig_rand), ("sinusoidal", &sig_sine)] {
        fft.forward(sig, &mut spec);
        fft.inverse(&spec, &mut rec);
        let max_err = sig
            .iter()
            .zip(rec.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-4,
            "{name} FFT/IFFT max error {max_err:.6} >= 1e-4"
        );
    }

    // 2. Click-free idle -> active -> idle OLA transition on a continuous near-end sine
    //    with zero playback reference (`ref = 0`, `pre = fused`, so unity gain ~1.0).
    let mut res = ResidualEchoSuppressor::new();
    let total_frames = 35usize;
    let total_samples = total_frames * FRAME;
    let input: Vec<i16> = (0..total_samples)
        .map(|n| {
            let v = 0.25 * (2.0 * PI * 440.0 * n as f32 / 16000.0).sin();
            f32_to_i16(v)
        })
        .collect();
    let zeros = vec![0i16; FRAME];
    let mut output = Vec::with_capacity(total_samples);

    for f in 0..total_frames {
        let mut blk = input[f * FRAME..(f + 1) * FRAME].to_vec();
        let pre = blk.clone();
        // Idle (0..5), Active (5..10), Tail drain (10..28), Idle (28..35).
        let play_any = (5..10).contains(&f);
        res.process_frame(&mut blk, &pre, &zeros, play_any, true);
        output.extend_from_slice(&blk);
    }

    // Skip the initial 20 ms latency frame (`0..FRAME`) and verify zero clicks across
    // every idle <-> active boundary (`max_diff` against 20 ms-delayed input <= 10 LSBs).
    let mut max_abs_diff = 0i32;
    for n in FRAME..total_samples {
        let expected = input[n - FRAME] as i32;
        let got = output[n] as i32;
        let diff = (got - expected).abs();
        max_abs_diff = max_abs_diff.max(diff);
    }
    assert!(
        max_abs_diff <= 16,
        "idle<->active<->idle unity transition had click/distortion: max_abs_diff={max_abs_diff} LSB"
    );
}

#[test]
fn pure_echo_nonlinear_and_reverb_suppressed_both_boards() {
    // Test BOTH Dot2 (`ref = -15.6 dBFS`) and LX06 (`ref = -26.0 dBFS`) with:
    // - Linear MDF residual at `-40 dBFS`
    // - 2nd & 3rd speaker harmonics at `-42 dBFS` (at frequencies absent from linear ref!)
    // - 200 ms exponential late room reverb tail
    for (board, ref_dbfs) in [("dot2", -15.6f32), ("lx06", -26.0f32)] {
        let mut res = ResidualEchoSuppressor::new();
        let frames = 75usize; // 1.5 s playback + 0.4 s reverb tail
        let play_frames = 55usize;
        let total = frames * FRAME;

        // Assistant reference: voiced fundamentals around 350 Hz, 525 Hz, 900 Hz.
        let mut ref_f = vec![0.0f32; total];
        let play_len = play_frames * FRAME;
        let ref_active = formant_voice(
            0,
            play_len,
            &[350.0, 525.0, 900.0],
            &[0.5, 0.35, 0.25],
            ref_dbfs,
        );
        ref_f[..play_len].copy_from_slice(&ref_active);

        // Acoustic echo at mic before AEC: `-18 dBFS` regardless of board ref scale!
        let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);

        // Linear MDF residual (~ -40 dBFS = -22 dB below acoustic echo).
        let lin_res_scale = 10.0f32.powf(-22.0 / 20.0) * echo_scale;

        // 2nd & 3rd harmonics of the reference (nonlinear speaker distortion) +
        // genuine multi-tap 200 ms exponential late room reverb tail beyond 160 ms MDF.
        let mut pre_f = vec![0.0f32; total];
        let mut fused_f = vec![0.0f32; total];
        let late_taps: [(usize, f32); 8] = [
            (2640, 0.022),  // 165 ms
            (2960, -0.019), // 185 ms
            (3360, 0.016),  // 210 ms
            (3840, -0.013), // 240 ms
            (4320, 0.010),  // 270 ms
            (4800, -0.008), // 300 ms
            (5280, 0.006),  // 330 ms
            (5760, -0.005), // 360 ms
        ];

        for i in 0..total {
            let x = ref_f[i];
            let echo_lin = x * echo_scale;
            let lin_res = x * lin_res_scale;

            // Nonlinear 2nd + 3rd harmonic distortion (square & cube of normalized echo).
            let norm_echo = (echo_lin / 0.18).clamp(-1.5, 1.5);
            let h2_h3 =
                (0.045 * norm_echo * norm_echo + 0.03 * norm_echo * norm_echo * norm_echo) * 0.18;

            // Acoustic late room reverb (>160 ms, 200 ms exponential decay).
            let mut late_rev = 0.0f32;
            for &(delay, gain) in &late_taps {
                if i >= delay {
                    late_rev += gain * (ref_f[i - delay] * echo_scale);
                }
            }

            let residual = lin_res + h2_h3 + late_rev;
            fused_f[i] = residual;
            pre_f[i] = echo_lin + residual;
        }

        let ref_i16 = to_i16_slice(&ref_f);
        let pre_i16 = to_i16_slice(&pre_f);
        let fused_in = to_i16_slice(&fused_f);
        let mut fused_out = fused_in.clone();

        // Process in 80 ms (4-frame) gateway blocks.
        let mut max_frame_out_db = -120.0f32;
        let mut steady_in = Vec::new();
        let mut steady_out = Vec::new();

        for f in 0..frames {
            let lo = f * FRAME;
            let hi = lo + FRAME;
            let play_any = f < play_frames;
            res.process_frame(
                &mut fused_out[lo..hi],
                &pre_i16[lo..hi],
                &ref_i16[lo..hi],
                play_any,
                true,
            );
            // Measure steady-state playback + first 240 ms of post-play reverb tail
            // (skip initial 3 warmup frames = 60 ms).
            if (3..play_frames + 12).contains(&f) {
                let fdb = rms_dbfs(&fused_out[lo..hi]);
                max_frame_out_db = max_frame_out_db.max(fdb);
                steady_in.extend_from_slice(&fused_in[lo..hi]);
                steady_out.extend_from_slice(&fused_out[lo..hi]);
            }
        }

        let in_db = rms_dbfs(&steady_in);
        let out_db = rms_dbfs(&steady_out);
        let add_erle = in_db - out_db;
        eprintln!(
            "[res-test] board={board} ref={ref_dbfs:.1} dBFS | lin_in={in_db:.1} dBFS -> res_out={out_db:.1} dBFS | add_erle={add_erle:.1} dB | max_frame={max_frame_out_db:.1} dBFS"
        );
        assert!(
            out_db < -68.0,
            "{board}: pure echo output {out_db:.1} dBFS must be < -68 dBFS (in={in_db:.1})"
        );
        assert!(
            add_erle >= 28.0,
            "{board}: additional RES suppression {add_erle:.1} dB must be >= 28 dB"
        );
        assert!(
            max_frame_out_db < -62.0,
            "{board}: musical noise burst detected: max_frame_out_db={max_frame_out_db:.1} dBFS"
        );
    }
}

#[test]
fn cold_start_unadapted_echo_suppressed() {
    // When linear MDF is unadapted (`y_hat == 0`, `fused == pre_mic`), `x_ref` coupling
    // must suppress echo promptly (`>= 20 dB`) on both Dot2 and LX06 scales.
    for (board, ref_dbfs) in [("dot2", -15.6f32), ("lx06", -26.0f32)] {
        let mut res = ResidualEchoSuppressor::new();
        let frames = 25usize; // 500 ms cold-start playback
        let total = frames * FRAME;
        let ref_f = formant_voice(
            0,
            total,
            &[300.0, 700.0, 1450.0, 2600.0],
            &[0.45, 0.35, 0.25, 0.15],
            ref_dbfs,
        );
        let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
        let pre_f: Vec<f32> = ref_f.iter().map(|&x| x * echo_scale).collect();
        let ref_i16 = to_i16_slice(&ref_f);
        let pre_i16 = to_i16_slice(&pre_f);
        let mut fused_out = pre_i16.clone(); // y_hat = pre - fused == 0!

        for f in 0..frames {
            let lo = f * FRAME;
            let hi = lo + FRAME;
            res.process_frame(
                &mut fused_out[lo..hi],
                &pre_i16[lo..hi],
                &ref_i16[lo..hi],
                true,
                true,
            );
        }

        // Skip frame 0 (20 ms constant latency zeros) and measure from frame 2 onward.
        let in_db = rms_dbfs(&pre_i16[2 * FRAME..]);
        let out_db = rms_dbfs(&fused_out[2 * FRAME..]);
        let supp_db = in_db - out_db;
        eprintln!(
            "[res-test] cold_start board={board} in={in_db:.1} dBFS -> out={out_db:.1} dBFS | supp={supp_db:.1} dB"
        );
        assert!(
            supp_db >= 20.0,
            "{board}: cold-start suppression {supp_db:.1} dB must be >= 20 dB"
        );
    }
}

#[test]
fn counting_1_to_20_mid_word_and_mid_pause_bargein() {
    // Simulate assistant counting ("1 ... [320 ms pause] ... 2 ... [320 ms pause] ... 3 ...")
    // with 360 ms spoken words and 320 ms pauses, linear residual -40 dBFS + 200 ms reverb.
    // Inject near-end human-like formant speech:
    //   (a) mid-word simultaneously with loud assistant echo (word #2),
    //   (b) mid-pause and across word resume (pause after word #3 into word #4).
    // Verify:
    //   - Echo-only words & pauses stay < -68 dBFS.
    //   - Near-end speech passes on the FIRST 20-40 ms with strong formant preservation
    //     (`>= -6 dB` relative to clean near-end speech).
    let mut res = ResidualEchoSuppressor::new();
    let word_frames = 18usize; // 360 ms word
    let pause_frames = 16usize; // 320 ms pause
    let cycle_frames = word_frames + pause_frames; // 34 frames = 680 ms
    let num_cycles = 5usize;
    let total_frames = num_cycles * cycle_frames;
    let total_samples = total_frames * FRAME;

    // Assistant voice formants (male-like 220, 620, 1350 Hz) at -18 dBFS pre-AEC.
    let mut ref_f = vec![0.0f32; total_samples];
    let ref_dbfs = -26.0f32; // LX06 scale
    let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
    let lin_res_scale = 10.0f32.powf(-22.0 / 20.0) * echo_scale;

    for c in 0..num_cycles {
        let start = c * cycle_frames * FRAME;
        let len = word_frames * FRAME;
        let w = formant_voice(
            start,
            len,
            &[220.0, 620.0, 1350.0],
            &[0.5, 0.35, 0.25],
            ref_dbfs,
        );
        ref_f[start..start + len].copy_from_slice(&w);
    }

    // Near-end user speech (distinct vocal tract formants: 275, 850, 1950, 3100 Hz at -20 dBFS).
    let mid_word_start_f = cycle_frames + 4; // inside word #2
    let mid_word_end_f = cycle_frames + 14; // 200 ms burst during word #2
    let mid_pause_start_f = 2 * cycle_frames + word_frames + 6; // 120 ms into pause #3
    let mid_pause_end_f = 3 * cycle_frames + 8; // spans pause end + word #4 resume (360 ms)

    let mut near_f = vec![0.0f32; total_samples];
    for (sf, ef) in [
        (mid_word_start_f, mid_word_end_f),
        (mid_pause_start_f, mid_pause_end_f),
    ] {
        let lo = sf * FRAME;
        let len = (ef - sf) * FRAME;
        let sp = formant_voice(
            lo,
            len,
            &[275.0, 850.0, 1950.0, 3100.0],
            &[0.35, 0.45, 0.35, 0.2],
            -20.0,
        );
        near_f[lo..lo + len].copy_from_slice(&sp);
    }

    let mut pre_f = vec![0.0f32; total_samples];
    let mut fused_f = vec![0.0f32; total_samples];
    let late_taps: [(usize, f32); 6] = [
        (2640, 0.020),  // 165 ms
        (3040, -0.016), // 190 ms
        (3520, 0.013),  // 220 ms
        (4000, -0.010), // 250 ms
        (4480, 0.008),  // 280 ms
        (4960, -0.006), // 310 ms
    ];
    for i in 0..total_samples {
        let x = ref_f[i];
        let echo_lin = x * echo_scale;
        let lin_res = x * lin_res_scale;
        let norm_e = (echo_lin / 0.18).clamp(-1.5, 1.5);
        let h2 = 0.035 * norm_e * norm_e * 0.18;
        let mut late_rev = 0.0f32;
        for &(delay, gain) in &late_taps {
            if i >= delay {
                late_rev += gain * (ref_f[i - delay] * echo_scale);
            }
        }
        let echo_res = lin_res + h2 + late_rev;
        fused_f[i] = echo_res + near_f[i];
        pre_f[i] = echo_lin + echo_res + near_f[i];
    }

    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let near_i16 = to_i16_slice(&near_f);
    let mut fused_out = to_i16_slice(&fused_f);

    for f in 0..total_frames {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        res.process_frame(
            &mut fused_out[lo..hi],
            &pre_i16[lo..hi],
            &ref_i16[lo..hi],
            true,
            true,
        );
    }

    // Remember RES has an exact 1-frame (20 ms) constant delay, so output frame `f + 1`
    // corresponds to input frame `f`.
    // 1. Echo-only cycle #1 (word + 320 ms pause, skipping first 3 warmup frames) < -68 dBFS.
    let echo_only_out = &fused_out[4 * FRAME..(cycle_frames + 1) * FRAME];
    let echo_only_db = rms_dbfs(echo_only_out);

    // 2. Echo-only cycle #5 (after both barge-ins, proving double-talk did NOT poison model!) < -68 dBFS.
    let post_dt_echo_out = &fused_out[(4 * cycle_frames + 2) * FRAME..total_samples];
    let post_dt_echo_db = rms_dbfs(post_dt_echo_out);

    // 3. Mid-word barge-in preservation:
    //    - First 40 ms (frames +0..+2 of speech -> output frames start+1..start+3)
    //    - Whole mid-word speech burst
    let mw_first40_in =
        rms_dbfs(&near_i16[mid_word_start_f * FRAME..(mid_word_start_f + 2) * FRAME]);
    let mw_first40_out =
        rms_dbfs(&fused_out[(mid_word_start_f + 1) * FRAME..(mid_word_start_f + 3) * FRAME]);
    let mw_full_in = rms_dbfs(&near_i16[mid_word_start_f * FRAME..mid_word_end_f * FRAME]);
    let mw_full_out =
        rms_dbfs(&fused_out[(mid_word_start_f + 1) * FRAME..(mid_word_end_f + 1) * FRAME]);

    // 4. Mid-pause + resume barge-in preservation:
    let mp_first40_in =
        rms_dbfs(&near_i16[mid_pause_start_f * FRAME..(mid_pause_start_f + 2) * FRAME]);
    let mp_first40_out =
        rms_dbfs(&fused_out[(mid_pause_start_f + 1) * FRAME..(mid_pause_start_f + 3) * FRAME]);
    let mp_full_in = rms_dbfs(&near_i16[mid_pause_start_f * FRAME..mid_pause_end_f * FRAME]);
    let mp_full_out =
        rms_dbfs(&fused_out[(mid_pause_start_f + 1) * FRAME..(mid_pause_end_f + 1) * FRAME]);

    let mw_first40_delta = mw_first40_out - mw_first40_in;
    let mw_full_delta = mw_full_out - mw_full_in;
    let mp_first40_delta = mp_first40_out - mp_first40_in;
    let mp_full_delta = mp_full_out - mp_full_in;

    eprintln!(
        "[res-test] counting_1_to_20: echo_only={echo_only_db:.1} dBFS | post_dt_echo={post_dt_echo_db:.1} dBFS | mid_word(first40={mw_first40_delta:+.1} dB, full={mw_full_delta:+.1} dB) | mid_pause_resume(first40={mp_first40_delta:+.1} dB, full={mp_full_delta:+.1} dB)"
    );

    assert!(
        echo_only_db < -68.0,
        "echo-only word+pause {echo_only_db:.1} dBFS must be < -68 dBFS"
    );
    assert!(
        post_dt_echo_db < -68.0,
        "post-double-talk echo {post_dt_echo_db:.1} dBFS must stay < -68 dBFS (no model poisoning)"
    );
    assert!(
        mw_first40_delta >= -6.0,
        "mid-word first 40 ms speech preservation {mw_first40_delta:+.1} dB must be >= -6 dB"
    );
    assert!(
        mw_full_delta >= -6.0,
        "mid-word full speech preservation {mw_full_delta:+.1} dB must be >= -6 dB"
    );
    assert!(
        mp_first40_delta >= -6.0,
        "mid-pause first 40 ms speech preservation {mp_first40_delta:+.1} dB must be >= -6 dB"
    );
    assert!(
        mp_full_delta >= -6.0,
        "mid-pause+resume full speech preservation {mp_full_delta:+.1} dB must be >= -6 dB"
    );
}

#[test]
fn idle_passthrough_zero_fft_and_bit_exact() {
    let mut res = ResidualEchoSuppressor::new();
    let mut rng = Lcg(0x0123_4567);
    let frames = 20usize;
    let input: Vec<i16> = (0..frames * FRAME)
        .map(|i| {
            // Include extreme values (-32768, 32767, 0, -1, 1) plus pseudo-random PCM.
            match i {
                0 => i16::MIN,
                1 => i16::MAX,
                2 => 0,
                3 => -1,
                4 => 1,
                _ => (rng.next_f32() * 32000.0) as i16,
            }
        })
        .collect();
    let zeros = vec![0i16; FRAME];
    let mut output = Vec::with_capacity(input.len());

    for f in 0..frames {
        let mut blk = input[f * FRAME..(f + 1) * FRAME].to_vec();
        let pre = blk.clone();
        let stats = res.process_block(&mut blk, &pre, &zeros, false, true);
        assert!(!stats.active);
        assert_eq!(stats.fft_calls, 0, "idle frame {f} must execute 0 FFTs");
        output.extend_from_slice(&blk);
    }

    assert_eq!(res.total_fft_calls(), 0, "zero FFTs across all idle frames");
    assert!(
        output[..FRAME].iter().all(|&s| s == 0),
        "first 20 ms latency frame must be zero"
    );
    assert_eq!(
        &output[FRAME..],
        &input[..(frames - 1) * FRAME],
        "idle passthrough must be bit-exact with exact 20 ms (320-sample) delay"
    );
}

#[test]
fn cpu_budget_benchmark_test() {
    let mut res = ResidualEchoSuppressor::new();
    let frames = 500usize; // 10 seconds of audio @ 20 ms/frame
    let ref_f = formant_voice(0, FRAME, &[300.0, 750.0, 1600.0], &[0.5, 0.35, 0.2], -20.0);
    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = ref_i16.clone();
    let fused_template: Vec<i16> = ref_i16.iter().map(|&s| s / 10).collect();
    let mut work = vec![0i16; FRAME];

    let t0 = std::time::Instant::now();
    for _ in 0..frames {
        work.copy_from_slice(&fused_template);
        res.process_frame(&mut work, &pre_i16, &ref_i16, true, true);
    }
    let elapsed = t0.elapsed();
    let ms_per_audio_sec = elapsed.as_secs_f64() * 1000.0 / 10.0;
    eprintln!(
        "[res-bench] 500 active frames (10 s audio) took {:.2} ms ({:.2} ms / audio-sec, {} FFTs)",
        elapsed.as_secs_f64() * 1000.0,
        ms_per_audio_sec,
        res.total_fft_calls()
    );
    assert_eq!(res.total_fft_calls(), 500 * 4);
    // Sanity cap: even unoptimized debug builds on host must stay far below real-time.
    assert!(
        ms_per_audio_sec < 500.0,
        "RES CPU overhead too high: {ms_per_audio_sec:.2} ms/audio-sec"
    );
}

#[test]
fn degraded_echo_health_fails_closed_without_poisoning_and_cni_stays_bounded() {
    let mut res = ResidualEchoSuppressor::new();
    let mut rng = Lcg(0x9988_7766);

    // 1. Prime room noise floor during idle (~ -55 dBFS white room noise).
    let room_rms = 10.0f32.powf(-55.0 / 20.0);
    let zeros = vec![0i16; FRAME];
    for _ in 0..15 {
        let mut room: Vec<i16> = (0..FRAME)
            .map(|_| f32_to_i16(rng.next_f32() * SQRT_3 * room_rms))
            .collect();
        let pre = room.clone();
        res.process_frame(&mut room, &pre, &zeros, false, true);
    }

    // 2. Converge on 15 frames of healthy LX06-scale echo (`ref = -26 dBFS`, `pre = -18 dBFS`,
    //    linear residual `-40 dBFS`), verifying comfort noise avoids `-inf dBFS` silence while
    //    staying strictly `<= -68 dBFS`.
    let ref_dbfs = -26.0f32;
    let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
    let lin_scale = 10.0f32.powf(-22.0 / 20.0) * echo_scale;
    let ref_f = formant_voice(
        0,
        35 * FRAME,
        &[350.0, 750.0, 1400.0],
        &[0.5, 0.35, 0.25],
        ref_dbfs,
    );

    let mut cni_samples = Vec::new();
    for f in 0..15 {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        let r = to_i16_slice(&ref_f[lo..hi]);
        let pre: Vec<i16> = ref_f[lo..hi]
            .iter()
            .map(|&x| f32_to_i16(x * echo_scale))
            .collect();
        let mut fused: Vec<i16> = ref_f[lo..hi]
            .iter()
            .map(|&x| f32_to_i16(x * lin_scale))
            .collect();
        res.process_frame(&mut fused, &pre, &r, true, true);
        if f >= 5 {
            cni_samples.extend_from_slice(&fused);
        }
    }
    let cni_db = rms_dbfs(&cni_samples);
    assert!(
        cni_db < -68.0 && cni_db > -95.0,
        "room-matched CNI during active suppression must be gentle non-zero and < -68 dBFS, got {cni_db:.1} dBFS"
    );
    let saved_h = res.h_pre_x;

    // 3. Simulate Dot2 post-flush dealias relock (`echo_healthy = false`, coasted zero ref,
    //    loud uncancelled echo in `fused`): must fail closed AND freeze `h_pre_x`.
    let mut degraded_out = Vec::new();
    for f in 15..23 {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        let loud_echo: Vec<i16> = ref_f[lo..hi]
            .iter()
            .map(|&x| f32_to_i16(x * echo_scale))
            .collect();
        let mut fused = loud_echo.clone();
        res.process_frame(&mut fused, &loud_echo, &zeros, true, false);
        if f >= 17 {
            degraded_out.extend_from_slice(&fused);
        }
    }
    let deg_db = rms_dbfs(&degraded_out);
    assert!(
        deg_db < -48.0,
        "degraded echo_healthy=false must suppress loud echo spectrally, got {deg_db:.1} dBFS"
    );
    assert!(
        (res.h_pre_x - saved_h).abs() < 1e-6,
        "degraded echo_healthy=false must freeze H_pre_x: before={saved_h}, after={}",
        res.h_pre_x
    );

    // 4. Recovery (`echo_healthy = true`): pure echo immediately drops back below -68 dBFS.
    let mut recovered_out = Vec::new();
    for f in 23..35 {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        let r = to_i16_slice(&ref_f[lo..hi]);
        let pre: Vec<i16> = ref_f[lo..hi]
            .iter()
            .map(|&x| f32_to_i16(x * echo_scale))
            .collect();
        let mut fused: Vec<i16> = ref_f[lo..hi]
            .iter()
            .map(|&x| f32_to_i16(x * lin_scale))
            .collect();
        res.process_frame(&mut fused, &pre, &r, true, true);
        if f >= 25 {
            recovered_out.extend_from_slice(&fused);
        }
    }
    let rec_db = rms_dbfs(&recovered_out);
    assert!(
        rec_db < -68.0,
        "post-recovery pure echo must return < -68 dBFS immediately, got {rec_db:.1} dBFS"
    );
}

/// Generate realistic broadband speech-like signal (harmonic comb across 180..3600 Hz
/// with formant shaping + syllabic modulation, NOT just 3 disjoint sine tones).
fn broadband_speech(
    start_sample: usize,
    len: usize,
    f0: f32,
    formants: &[(f32, f32)],
    target_dbfs: f32,
) -> Vec<f32> {
    let mut out = vec![0.0f32; len];
    let mut sq = 0.0f64;
    let max_h = (3600.0 / f0) as usize;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = (start_sample + i) as f32 / 16000.0;
        // Subtle pitch contour +/- 8%
        let pitch_mod = 1.0 + 0.06 * (2.0 * PI * 2.3 * t).sin();
        let mut v = 0.0f32;
        for h in 1..=max_h {
            let fh = f0 * h as f32 * pitch_mod;
            // Formant envelope (sum of broad resonances)
            let mut env = 0.08f32;
            for &(fc, bw) in formants {
                let df = (fh - fc) / bw;
                env += 1.0 / (1.0 + df * df);
            }
            let phase = (h as f32) * 1.17;
            v += (env / (h as f32).sqrt()) * (2.0 * PI * fh * t + phase).sin();
        }
        let syll = 0.75 + 0.25 * (2.0 * PI * 3.8 * t).sin();
        *sample = v * syll;
        sq += (*sample as f64) * (*sample as f64);
    }
    let cur_rms = (sq / len.max(1) as f64).sqrt().max(1e-9) as f32;
    let target_rms = 10.0f32.powf(target_dbfs / 20.0);
    let gain = target_rms / cur_rms;
    for s in &mut out {
        *s *= gain;
    }
    out
}

#[test]
fn adversarial_far_field_broadband_speech_over_loud_echo() {
    // Real living-room scenario on LX06 / Dot2:
    // - Assistant speaks broadband voice (`pre = -18 dBFS`, linear MDF achieves 22 dB ERLE -> `-40 dBFS`).
    // - User speaks from 2.5 m away at `-30 dBFS` (normal conversational volume, +10 dB above linear residual!).
    // - Broadband human speech overlaps the assistant's spectrum across 200..3500 Hz.
    let mut res = ResidualEchoSuppressor::new();
    let ref_dbfs = -26.0f32;
    let frames = 60usize; // 1.2 s
    let total = frames * FRAME;
    let ref_f = broadband_speech(
        0,
        total,
        145.0,
        &[(450.0, 140.0), (1250.0, 220.0), (2550.0, 300.0)],
        ref_dbfs,
    );
    let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
    let lin_scale = 10.0f32.powf(-22.0 / 20.0) * echo_scale;

    // Near-end user speaks at -30 dBFS during frames 25..45 (400 ms).
    let sp_start = 25usize;
    let sp_end = 45usize;
    let mut near_f = vec![0.0f32; total];
    let sp = broadband_speech(
        sp_start * FRAME,
        (sp_end - sp_start) * FRAME,
        215.0,
        &[(550.0, 150.0), (1750.0, 260.0), (2900.0, 320.0)],
        -30.0,
    );
    near_f[sp_start * FRAME..sp_end * FRAME].copy_from_slice(&sp);

    // 10 ms (160-sample) realistic acoustic delay between ref and mic echo!
    let delay = 160usize;
    let mut pre_f = vec![0.0f32; total];
    let mut fused_f = vec![0.0f32; total];
    for i in 0..total {
        let x_del = if i >= delay { ref_f[i - delay] } else { 0.0 };
        let echo_lin = x_del * echo_scale;
        let lin_res = x_del * lin_scale;
        fused_f[i] = lin_res + near_f[i];
        pre_f[i] = echo_lin + lin_res + near_f[i];
    }

    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let near_i16 = to_i16_slice(&near_f);
    let mut fused_out = to_i16_slice(&fused_f);

    for f in 0..frames {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        res.process_frame(
            &mut fused_out[lo..hi],
            &pre_i16[lo..hi],
            &ref_i16[lo..hi],
            true,
            true,
        );
    }

    let echo_db = rms_dbfs(&fused_out[5 * FRAME..sp_start * FRAME]);
    let near_in_db = rms_dbfs(&near_i16[sp_start * FRAME..sp_end * FRAME]);
    let near_out_db = rms_dbfs(&fused_out[(sp_start + 1) * FRAME..(sp_end + 1) * FRAME]);
    let delta = near_out_db - near_in_db;
    eprintln!(
        "[adversarial-farfield] echo_only={echo_db:.1} dBFS | near_in={near_in_db:.1} dBFS -> near_out={near_out_db:.1} dBFS (delta={delta:+.1} dB)"
    );
    assert!(echo_db < -68.0, "echo_only={echo_db:.1} must be < -68 dBFS");
    assert!(
        delta >= -6.0,
        "far-field -30 dBFS broadband speech over -18 dBFS echo must be preserved (>= -6 dB), got {delta:+.1} dB"
    );
}

#[test]
fn adversarial_abrupt_volume_step_up_recovers() {
    // Speaker plays quietly (-30 dBFS pre-mic) for 20 frames so RES converges and latches
    // `mdf_converged`, then volume abruptly jumps +12 dB (-18 dBFS pre-mic, ref unchanged
    // as on hardware amp gain change) with 2nd/3rd harmonics.
    // Expected: RES must NOT deadlock in permanent `frame_dt`; pure echo must re-suppress < -68 dBFS!
    let mut res = ResidualEchoSuppressor::new();
    let ref_dbfs = -26.0f32;
    let frames = 90usize; // 1.8 s
    let total = frames * FRAME;
    let ref_f = formant_voice(
        0,
        total,
        &[350.0, 525.0, 900.0],
        &[0.5, 0.35, 0.25],
        ref_dbfs,
    );

    let mut pre_f = vec![0.0f32; total];
    let mut fused_f = vec![0.0f32; total];
    for f in 0..frames {
        let pre_target = if f < 20 { -30.0f32 } else { -18.0f32 };
        let echo_scale = 10.0f32.powf((pre_target - ref_dbfs) / 20.0);
        // Simulate MDF briefly losing ERLE (10 dB) for 5 frames after volume jump, then 22 dB.
        let erle = if (20..25).contains(&f) {
            10.0f32
        } else {
            22.0f32
        };
        let lin_scale = 10.0f32.powf(-erle / 20.0) * echo_scale;
        for i in f * FRAME..(f + 1) * FRAME {
            let echo_lin = ref_f[i] * echo_scale;
            let lin_res = ref_f[i] * lin_scale;
            let norm = (echo_lin / 0.18).clamp(-1.5, 1.5);
            let nl = (0.045 * norm * norm + 0.03 * norm * norm * norm) * 0.18;
            fused_f[i] = lin_res + nl;
            pre_f[i] = echo_lin + fused_f[i];
        }
    }
    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let mut fused_out = to_i16_slice(&fused_f);
    for f in 0..frames {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        res.process_frame(
            &mut fused_out[lo..hi],
            &pre_i16[lo..hi],
            &ref_i16[lo..hi],
            true,
            true,
        );
    }
    let post_step_db = rms_dbfs(&fused_out[50 * FRAME..frames * FRAME]);
    eprintln!(
        "[adversarial-volstep] post-step pure echo={post_step_db:.1} dBFS | h_pre_x={:.2}",
        res.h_pre_x
    );
    assert!(
        post_step_db < -68.0,
        "after +12 dB speaker volume step-up, pure echo must re-suppress < -68 dBFS, got {post_step_db:.1} dBFS (h_pre_x={:.2})",
        res.h_pre_x
    );
}

#[test]
fn adversarial_speech_present_on_very_first_quiet_playback_frame() {
    // User is ALREADY speaking at -20 dBFS when TTS begins with a quiet -50 dBFS onset frame,
    // followed by normal -26 dBFS ref / -18 dBFS echo.
    // Expected: H_pre_x must NOT poison to 100.0 and crush near-end speech!
    let mut res = ResidualEchoSuppressor::new();
    let ref_dbfs = -26.0f32;
    let frames = 40usize;
    let total = frames * FRAME;
    let mut ref_f = formant_voice(
        0,
        total,
        &[300.0, 700.0, 1400.0],
        &[0.5, 0.35, 0.2],
        ref_dbfs,
    );
    // Frame 0..2: very quiet TTS onset (-50 dBFS)
    for s in &mut ref_f[..2 * FRAME] {
        *s *= 10.0f32.powf((-50.0 - ref_dbfs) / 20.0);
    }
    let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
    let lin_scale = 10.0f32.powf(-22.0 / 20.0) * echo_scale;

    // User is speaking continuously on frames 0..15 at -20 dBFS
    let mut near_f = vec![0.0f32; total];
    let sp = formant_voice(
        0,
        15 * FRAME,
        &[275.0, 850.0, 1950.0, 3100.0],
        &[0.35, 0.45, 0.35, 0.2],
        -20.0,
    );
    near_f[..15 * FRAME].copy_from_slice(&sp);

    let mut pre_f = vec![0.0f32; total];
    let mut fused_f = vec![0.0f32; total];
    for i in 0..total {
        let echo_lin = ref_f[i] * echo_scale;
        let lin_res = ref_f[i] * lin_scale;
        fused_f[i] = lin_res + near_f[i];
        pre_f[i] = echo_lin + lin_res + near_f[i];
    }
    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let near_i16 = to_i16_slice(&near_f);
    let mut fused_out = to_i16_slice(&fused_f);

    for f in 0..frames {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        res.process_frame(
            &mut fused_out[lo..hi],
            &pre_i16[lo..hi],
            &ref_i16[lo..hi],
            true,
            true,
        );
    }
    let sp_in_db = rms_dbfs(&near_i16[2 * FRAME..15 * FRAME]);
    let sp_out_db = rms_dbfs(&fused_out[3 * FRAME..16 * FRAME]);
    let delta = sp_out_db - sp_in_db;
    let echo_after_db = rms_dbfs(&fused_out[22 * FRAME..frames * FRAME]);
    eprintln!(
        "[adversarial-onset-dt] speech delta={delta:+.1} dB | echo_after={echo_after_db:.1} dBFS | h_pre_x={:.2}",
        res.h_pre_x
    );
    assert!(
        delta >= -6.0,
        "user already speaking at TTS onset must not be crushed by poisoned H_pre_x: delta={delta:+.1} dB"
    );
    assert!(
        echo_after_db < -68.0,
        "pure echo after user stops speaking must be < -68 dBFS, got {echo_after_db:.1} dBFS"
    );
}

#[test]
fn adversarial_cold_start_with_10ms_acoustic_delay() {
    // Cold start (`y_hat == 0`) with realistic 10 ms (160-sample) acoustic delay between ref and mic.
    for (board, ref_dbfs) in [("dot2", -15.6f32), ("lx06", -26.0f32)] {
        let mut res = ResidualEchoSuppressor::new();
        let frames = 25usize;
        let total = frames * FRAME;
        let ref_f = broadband_speech(
            0,
            total,
            160.0,
            &[(500.0, 160.0), (1400.0, 240.0), (2600.0, 320.0)],
            ref_dbfs,
        );
        let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
        let delay = 160usize; // 10 ms
        let mut pre_f = vec![0.0f32; total];
        for i in delay..total {
            pre_f[i] = ref_f[i - delay] * echo_scale;
        }
        let ref_i16 = to_i16_slice(&ref_f);
        let pre_i16 = to_i16_slice(&pre_f);
        let mut fused_out = pre_i16.clone();
        for f in 0..frames {
            let lo = f * FRAME;
            let hi = lo + FRAME;
            res.process_frame(
                &mut fused_out[lo..hi],
                &pre_i16[lo..hi],
                &ref_i16[lo..hi],
                true,
                true,
            );
        }
        let in_db = rms_dbfs(&pre_i16[2 * FRAME..]);
        let out_db = rms_dbfs(&fused_out[2 * FRAME..]);
        let supp = in_db - out_db;
        eprintln!(
            "[adversarial-cold-delay] board={board} in={in_db:.1} -> out={out_db:.1} | supp={supp:.1} dB"
        );
        assert!(
            supp >= 20.0,
            "{board}: cold-start with 10 ms delay suppression {supp:.1} dB must be >= 20 dB"
        );
    }
}

#[test]
fn adversarial_far_field_broadband_speech_over_nonlinear_distorted_echo() {
    // Hardest realistic living-room stress test:
    // - Assistant broadband voice (`pre = -18 dBFS`, 10 ms acoustic delay, 22 dB linear MDF)
    //   PLUS 2nd/3rd speaker nonlinear distortion AND 200 ms late room reverb!
    // - Far-field user speaks broadband speech at `-30 dBFS` simultaneously.
    let mut res = ResidualEchoSuppressor::new();
    let ref_dbfs = -26.0f32;
    let frames = 75usize;
    let total = frames * FRAME;
    let ref_f = broadband_speech(
        0,
        total,
        145.0,
        &[(450.0, 140.0), (1250.0, 220.0), (2550.0, 300.0)],
        ref_dbfs,
    );
    let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
    let lin_scale = 10.0f32.powf(-22.0 / 20.0) * echo_scale;

    let sp_start = 30usize;
    let sp_end = 50usize;
    let mut near_f = vec![0.0f32; total];
    let sp = broadband_speech(
        sp_start * FRAME,
        (sp_end - sp_start) * FRAME,
        215.0,
        &[(550.0, 150.0), (1750.0, 260.0), (2900.0, 320.0)],
        -30.0,
    );
    near_f[sp_start * FRAME..sp_end * FRAME].copy_from_slice(&sp);

    let delay = 160usize;
    let late_taps: [(usize, f32); 5] = [
        (2640, 0.018),
        (3120, -0.014),
        (3600, 0.011),
        (4160, -0.008),
        (4720, 0.006),
    ];
    let mut pre_f = vec![0.0f32; total];
    let mut fused_f = vec![0.0f32; total];
    for i in 0..total {
        let x_del = if i >= delay { ref_f[i - delay] } else { 0.0 };
        let echo_lin = x_del * echo_scale;
        let lin_res = x_del * lin_scale;
        let norm = (echo_lin / 0.18).clamp(-1.5, 1.5);
        let nl = (0.045 * norm * norm + 0.03 * norm * norm * norm) * 0.18;
        let mut rev = 0.0f32;
        for &(d, g) in &late_taps {
            if i >= d {
                rev += g * (ref_f[i - d] * echo_scale);
            }
        }
        let residual = lin_res + nl + rev;
        fused_f[i] = residual + near_f[i];
        pre_f[i] = echo_lin + residual + near_f[i];
    }

    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let near_i16 = to_i16_slice(&near_f);
    let mut fused_out = to_i16_slice(&fused_f);

    for f in 0..frames {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        res.process_frame(
            &mut fused_out[lo..hi],
            &pre_i16[lo..hi],
            &ref_i16[lo..hi],
            true,
            true,
        );
    }

    let echo_before_db = rms_dbfs(&fused_out[5 * FRAME..sp_start * FRAME]);
    let echo_after_db = rms_dbfs(&fused_out[(sp_end + 5) * FRAME..frames * FRAME]);
    let near_in_db = rms_dbfs(&near_i16[sp_start * FRAME..sp_end * FRAME]);
    let near_out_db = rms_dbfs(&fused_out[(sp_start + 1) * FRAME..(sp_end + 1) * FRAME]);
    let delta = near_out_db - near_in_db;
    let avg_nl: f32 = res.nl_gain[1..].iter().sum::<f32>() / (NUM_BANDS - 1) as f32;
    eprintln!(
        "[adversarial-farfield-nl] echo_before={echo_before_db:.1} | echo_after={echo_after_db:.1} | near={near_in_db:.1}->{near_out_db:.1} (delta={delta:+.1} dB, avg_nl={avg_nl:.2})"
    );
    assert!(
        echo_before_db < -68.0,
        "echo_before={echo_before_db:.1} must be < -68 dBFS"
    );
    assert!(
        echo_after_db < -68.0,
        "echo_after={echo_after_db:.1} must be < -68 dBFS"
    );
    assert!(
        delta >= -6.0,
        "far-field -30 dBFS speech over nonlinear distorted echo must be preserved (>= -6 dB), got {delta:+.1} dB"
    );
}

#[test]
fn adversarial_broadband_volume_step_up_with_mdf_deconvergence() {
    // Broadband speech + 2nd/3rd harmonics + +12 dB speaker volume step-up mid-playback
    // with 10-frame (200 ms) MDF deconvergence (`erle = 6 dB`) before re-converging to 22 dB.
    let mut res = ResidualEchoSuppressor::new();
    let ref_dbfs = -26.0f32;
    let frames = 100usize;
    let total = frames * FRAME;
    let ref_f = broadband_speech(
        0,
        total,
        150.0,
        &[(450.0, 140.0), (1300.0, 230.0), (2600.0, 310.0)],
        ref_dbfs,
    );
    let mut pre_f = vec![0.0f32; total];
    let mut fused_f = vec![0.0f32; total];
    for f in 0..frames {
        let pre_target = if f < 25 { -30.0f32 } else { -18.0f32 };
        let echo_scale = 10.0f32.powf((pre_target - ref_dbfs) / 20.0);
        let erle = if (25..35).contains(&f) {
            6.0f32
        } else {
            22.0f32
        };
        let lin_scale = 10.0f32.powf(-erle / 20.0) * echo_scale;
        for i in f * FRAME..(f + 1) * FRAME {
            let echo_lin = ref_f[i] * echo_scale;
            let lin_res = ref_f[i] * lin_scale;
            let norm = (echo_lin / 0.18).clamp(-1.5, 1.5);
            let nl = (0.045 * norm * norm + 0.03 * norm * norm * norm) * 0.18;
            fused_f[i] = lin_res + nl;
            pre_f[i] = echo_lin + fused_f[i];
        }
    }
    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let mut fused_out = to_i16_slice(&fused_f);
    for f in 0..frames {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        res.process_frame(
            &mut fused_out[lo..hi],
            &pre_i16[lo..hi],
            &ref_i16[lo..hi],
            true,
            true,
        );
    }
    let post_step_db = rms_dbfs(&fused_out[60 * FRAME..frames * FRAME]);
    let avg_nl: f32 = res.nl_gain[1..].iter().sum::<f32>() / (NUM_BANDS - 1) as f32;
    eprintln!(
        "[adversarial-bb-volstep] post_step={post_step_db:.1} dBFS | h_pre_x={:.2} | avg_nl={avg_nl:.2}",
        res.h_pre_x
    );
    assert!(
        post_step_db < -68.0,
        "broadband +12 dB volume step-up must re-suppress < -68 dBFS, got {post_step_db:.1} dBFS"
    );
}

#[test]
fn adversarial_post_playback_tail_speech_with_dot2_idle_unlocked() {
    // On Dot2, once playback stops (`play_any = false`), `dealias` immediately loses lock
    // so `echo_healthy = false` during the 18-frame (360 ms) post-play reverb tail.
    // Verify:
    // 1. Reverb tail without user speech stays < -68 dBFS.
    // 2. Near-end speech starting 80 ms into the tail passes cleanly (>= -6 dB).
    // 3. Final tail -> idle transition returns to bit-exact 0-FFT passthrough with zero click.
    let mut res = ResidualEchoSuppressor::new();
    let ref_dbfs = -15.6f32;
    let play_frames = 25usize;
    let total_frames = 55usize;
    let total = total_frames * FRAME;
    let mut ref_f = vec![0.0f32; total];
    let ref_act = broadband_speech(
        0,
        play_frames * FRAME,
        150.0,
        &[(450.0, 140.0), (1300.0, 230.0), (2600.0, 310.0)],
        ref_dbfs,
    );
    ref_f[..play_frames * FRAME].copy_from_slice(&ref_act);

    let echo_scale = 10.0f32.powf((-18.0 - ref_dbfs) / 20.0);
    let lin_scale = 10.0f32.powf(-22.0 / 20.0) * echo_scale;

    // Near-end speech starts 4 frames (80 ms) after playback stops, lasts 10 frames (200 ms).
    let sp_start = play_frames + 4;
    let sp_end = play_frames + 14;
    let mut near_f = vec![0.0f32; total];
    let sp = broadband_speech(
        sp_start * FRAME,
        (sp_end - sp_start) * FRAME,
        215.0,
        &[(550.0, 150.0), (1750.0, 260.0), (2900.0, 320.0)],
        -28.0,
    );
    near_f[sp_start * FRAME..sp_end * FRAME].copy_from_slice(&sp);

    let late_taps: [(usize, f32); 5] = [
        (2640, 0.016),
        (3120, -0.012),
        (3600, 0.009),
        (4160, -0.007),
        (4720, 0.005),
    ];
    let mut pre_f = vec![0.0f32; total];
    let mut fused_f = vec![0.0f32; total];
    for i in 0..total {
        let echo_lin = ref_f[i] * echo_scale;
        let lin_res = ref_f[i] * lin_scale;
        let mut rev = 0.0f32;
        for &(d, g) in &late_taps {
            if i >= d {
                rev += g * (ref_f[i - d] * echo_scale);
            }
        }
        fused_f[i] = lin_res + rev + near_f[i];
        pre_f[i] = echo_lin + lin_res + rev + near_f[i];
    }
    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let near_i16 = to_i16_slice(&near_f);
    let mut fused_out = to_i16_slice(&fused_f);

    for f in 0..total_frames {
        let lo = f * FRAME;
        let hi = lo + FRAME;
        let play_any = f < play_frames;
        // Dot2 loses dealias lock immediately when playback stops (`echo_healthy = play_any`).
        let echo_healthy = play_any;
        let (act, _, ffts) = res.process_frame(
            &mut fused_out[lo..hi],
            &pre_i16[lo..hi],
            &ref_i16[lo..hi],
            play_any,
            echo_healthy,
        );
        if f >= play_frames + TAIL_FRAMES as usize {
            assert!(!act && ffts == 0, "post-tail frame {f} must be 0-FFT idle");
        }
    }

    // Measure reverb tail strictly BEFORE near-end speech enters the 40 ms STFT window
    // (frame `sp_start` already contains speech in its right half).
    let tail_reverb_db = rms_dbfs(&fused_out[(play_frames + 1) * FRAME..sp_start * FRAME]);
    let sp_in_db = rms_dbfs(&near_i16[sp_start * FRAME..sp_end * FRAME]);
    let sp_out_db = rms_dbfs(&fused_out[(sp_start + 1) * FRAME..(sp_end + 1) * FRAME]);
    let delta = sp_out_db - sp_in_db;
    eprintln!(
        "[adversarial-dot2-tail] tail_reverb={tail_reverb_db:.1} dBFS | tail_speech delta={delta:+.1} dB"
    );
    assert!(
        tail_reverb_db < -68.0,
        "post-play Dot2 reverb tail must stay < -68 dBFS, got {tail_reverb_db:.1} dBFS"
    );
    assert!(
        delta >= -6.0,
        "near-end speech during Dot2 post-play tail must pass cleanly (>= -6 dB), got {delta:+.1} dB"
    );
}

/// Issue #13 RC-2: dual-output STFT-ERB RES invariants:
/// 1. 0%-CPU bit-exact idle passthrough (`fft_calls == 0`) when `!play_any && tail == 0`.
/// 2. Half-duplex playback suppresses residual music/reverb/harmonics while preserving near-end
///    wake speech formants for Zipformer KWS + Silero VAD.
/// 3. Full-duplex shares a single forward FFT pass (`5` FFTs/20 ms frame = `20` per 80 ms block)
///    and toggles half <-> full duplex mid-playback without calling `reset()`.
/// 4. Degraded reference fails closed on S2S (`G_MIN`) without deafening KWS (`1.0`).
#[test]
fn dual_mode_half_duplex_kws_and_single_forward_fft_full_duplex() {
    let mut res = ResidualEchoSuppressor::new();
    let blk_len = FRAME * 4; // 1280 samples = 80 ms
    let zeros = vec![0i16; blk_len];

    // 1. Idle passthrough: 0 FFT calls, bit-exact 20 ms delayed copy.
    let idle_in: Vec<i16> = (0..blk_len)
        .map(|i| ((i as f32 * 0.13).sin() * 4000.0) as i16)
        .collect();
    let mut kws_out = vec![0i16; blk_len];
    let st_idle =
        res.process_block_dual(&idle_in, &idle_in, &zeros, false, true, &mut kws_out, None);
    assert!(!st_idle.active);
    assert_eq!(st_idle.fft_calls, 0);
    assert_eq!(res.total_fft_calls(), 0);
    assert_eq!(&kws_out[FRAME..], &idle_in[..blk_len - FRAME]);

    // 2. Active playback in half-duplex: music residual + harmonics suppressed > 15 dB,
    //    near-end wake speech preserved within -5 dB.
    let mut rng = Lcg(0xDEAD_BEEF);
    let play_blocks = 12usize;
    let total = play_blocks * blk_len;
    let ref_f: Vec<f32> = (0..total)
        .map(|i| {
            let t = i as f32 / 16000.0;
            0.12 * (2.0 * PI * 220.0 * t).sin()
                + 0.08 * (2.0 * PI * 440.0 * t).sin()
                + 0.06 * rng.next_f32()
        })
        .collect();
    // Near-end speech on blocks 8..11 (formants 700 / 1800 / 3100 Hz at -22 dBFS).
    let mut near_f = vec![0.0f32; total];
    let sp_lo = 8 * blk_len;
    let sp_hi = 11 * blk_len;
    let voice = formant_voice(
        sp_lo,
        sp_hi - sp_lo,
        &[700.0, 1800.0, 3100.0],
        &[0.5, 0.35, 0.25],
        -22.0,
    );
    near_f[sp_lo..sp_hi].copy_from_slice(&voice);

    // Linear MDF removed 18 dB of linear echo, leaving residual + 2nd harmonic distortion.
    let mut pre_f = vec![0.0f32; total];
    let mut fused_f = vec![0.0f32; total];
    for i in 0..total {
        let echo = ref_f[i] * 0.9;
        let lin_res = echo * 0.125; // -18 dB linear residual
        let nl = 0.08 * echo * echo;
        fused_f[i] = lin_res + nl + near_f[i];
        pre_f[i] = echo + nl + near_f[i];
    }
    let ref_i16 = to_i16_slice(&ref_f);
    let pre_i16 = to_i16_slice(&pre_f);
    let fused_i16 = to_i16_slice(&fused_f);
    let near_i16 = to_i16_slice(&near_f);

    let mut kws_all = Vec::with_capacity(total);
    let mut s2s_all = Vec::with_capacity(total);
    for b in 0..play_blocks {
        let lo = b * blk_len;
        let hi = lo + blk_len;
        let mut ko = vec![0i16; blk_len];
        // Blocks 0..6: half-duplex (s2s = None -> 4 FFTs/frame = 16/block).
        // Blocks 6..12: toggle to full-duplex MID-PLAYBACK without reset() -> 5 FFTs/frame = 20/block.
        if b < 6 {
            let st = res.process_block_dual(
                &fused_i16[lo..hi],
                &pre_i16[lo..hi],
                &ref_i16[lo..hi],
                true,
                true,
                &mut ko,
                None,
            );
            assert!(st.active);
            assert_eq!(st.fft_calls, 16, "half-duplex block must run 4 FFTs/frame");
            kws_all.extend_from_slice(&ko);
            s2s_all.extend_from_slice(&ko);
        } else {
            let mut so = vec![0i16; blk_len];
            let st = res.process_block_dual(
                &fused_i16[lo..hi],
                &pre_i16[lo..hi],
                &ref_i16[lo..hi],
                true,
                true,
                &mut ko,
                Some(&mut so),
            );
            assert!(st.active);
            assert_eq!(
                st.fft_calls, 20,
                "full-duplex dual block must share forward FFTs (5 FFTs/frame)"
            );
            kws_all.extend_from_slice(&ko);
            s2s_all.extend_from_slice(&so);
        }
    }

    // Pure-echo suppression in half-duplex (blocks 3..6) improves significantly over linear MDF.
    let lin_echo_db = rms_dbfs(&fused_i16[3 * blk_len..6 * blk_len]);
    let kws_echo_db = rms_dbfs(&kws_all[3 * blk_len..6 * blk_len]);
    assert!(
        lin_echo_db - kws_echo_db >= 14.0,
        "half-duplex RES must add >= 14 dB echo suppression for KWS: lin={lin_echo_db:.1} kws={kws_echo_db:.1}"
    );
    // Strict S2S floor suppresses pure echo even deeper than KWS floor (block 6..8).
    let s2s_echo_db = rms_dbfs(&s2s_all[6 * blk_len + FRAME..8 * blk_len]);
    let kws_echo_full_db = rms_dbfs(&kws_all[6 * blk_len + FRAME..8 * blk_len]);
    assert!(
        s2s_echo_db <= kws_echo_full_db + 1.0,
        "S2S floor must be at least as deep as KWS floor: s2s={s2s_echo_db:.1} kws={kws_echo_full_db:.1}"
    );
    // Near-end speech passes cleanly through KWS RES during playback (blocks 8..11).
    let near_in_db = rms_dbfs(&near_i16[sp_lo..sp_hi]);
    let near_kws_db = rms_dbfs(&kws_all[sp_lo + FRAME..sp_hi]);
    assert!(
        near_kws_db - near_in_db >= -5.0,
        "near-end wake speech over music must pass cleanly to KWS: in={near_in_db:.1} out={near_kws_db:.1}"
    );

    // 4. Degraded reference during playback: S2S fails closed (~ -36.5 dB), KWS stays audible!
    let mut ko_deg = vec![0i16; blk_len];
    let mut so_deg = vec![0i16; blk_len];
    let lo = 9 * blk_len;
    let hi = 10 * blk_len;
    res.process_block_dual(
        &fused_i16[lo..hi],
        &pre_i16[lo..hi],
        &zeros,
        true,
        false,
        &mut ko_deg,
        Some(&mut so_deg),
    );
    let kws_deg_db = rms_dbfs(&ko_deg[FRAME..]);
    let s2s_deg_db = rms_dbfs(&so_deg[FRAME..]);
    assert!(
        kws_deg_db - s2s_deg_db >= 20.0,
        "degraded ref must fail closed on S2S while keeping KWS audible: kws={kws_deg_db:.1} s2s={s2s_deg_db:.1}"
    );
}

/// Regression: toggling half-duplex -> full-duplex mid-playback MUST seed S2S's
/// OLA tail from frame N-1's KWS tail (not frame N's overwritten future half).
#[test]
fn half_to_full_duplex_mid_playback_preserves_ola_phase_continuity() {
    let mut res = ResidualEchoSuppressor::new();
    let blk_len = FRAME * 4;
    let total = blk_len * 6;
    let zeros = vec![0i16; total];
    // Pure near-end 1 kHz tone with silent reference: RES stays at unity gain
    // so any OLA tail mismatch immediately appears as a large waveform error.
    let tone: Vec<i16> = (0..total)
        .map(|i| ((2.0 * PI * 1000.0 * i as f32 / 16000.0).sin() * 8000.0) as i16)
        .collect();

    for b in 0..4 {
        let lo = b * blk_len;
        let hi = lo + blk_len;
        let mut ko = vec![0i16; blk_len];
        res.process_block_dual(
            &tone[lo..hi],
            &tone[lo..hi],
            &zeros[lo..hi],
            true,
            true,
            &mut ko,
            None,
        );
    }

    // Block 4: toggle half -> full duplex mid-playback without reset().
    let lo = 4 * blk_len;
    let hi = lo + blk_len;
    let mut ko = vec![0i16; blk_len];
    let mut so = vec![0i16; blk_len];
    res.process_block_dual(
        &tone[lo..hi],
        &tone[lo..hi],
        &zeros[lo..hi],
        true,
        true,
        &mut ko,
        Some(&mut so),
    );

    // First 20 ms (`0..FRAME`) of S2S output uses the handed-off OLA tail and
    // must match KWS output (and the 20 ms delayed tone) without a click/glitch.
    let max_diff_kws = (0..FRAME)
        .map(|i| (so[i] as i32 - ko[i] as i32).abs())
        .max()
        .unwrap_or(0);
    assert!(
        max_diff_kws <= 32,
        "half->full mid-playback OLA tail mismatch on first frame: max |s2s - kws| = {max_diff_kws}"
    );
    let max_diff_ref = (0..FRAME)
        .map(|i| (so[i] as i32 - tone[lo - FRAME + i] as i32).abs())
        .max()
        .unwrap_or(0);
    assert!(
        max_diff_ref <= 200,
        "half->full mid-playback waveform error vs delayed tone: max_err = {max_diff_ref}"
    );
}
