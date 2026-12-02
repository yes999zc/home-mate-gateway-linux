//! Single-channel STFT-ERB Residual Echo Suppressor (RES) for full-duplex S2S.
//!
//! Runs in the frequency domain AFTER per-mic SpeexDSP linear MDF cancellation
//! and seven-mic fusion (`aec::Pipeline`), suppressing the three echo components
//! that linear MDF alone cannot eliminate:
//! 1. Linear MDF residual / misadjustment (`lambda[b] * B_y[b]`),
//! 2. Late room reverberation tails beyond the 160 ms MDF window (`E_tail[b]`),
//! 3. Nonlinear speaker distortion (2nd/3rd harmonics & IMD) plus scale-invariant
//!    cold-start echo before MDF convergence (`R_nl[b]`).
//!
//! Because suppression is spectral per ERB band rather than a time-domain binary
//! mute gate, near-end human speech formants pass immediately on the first 20 ms
//! frame even during active loudspeaker playback, while pure echo stays below
//! `-68 dBFS` across both Dot2 (`ref ≈ -15.6 dBFS`) and LX06 (`ref ≈ -26 dBFS`)
//! reference scales.
//!
//! Zero external crates: reuses the vendored SpeexDSP `spx_fft_*` (`kiss_fftr`)
//! already compiled into `libspeexdsp_aec.a` by `build.rs`.
//! Zero heap allocations inside `process_frame` / `process_block`.
//! Zero FFTs executed during idle (`!play_any && tail_frames_left == 0`).

use std::ffi::c_void;
use std::os::raw::c_int;

/// Hop size (20 ms @ 16 kHz) matching `aec::FRAME`.
pub const FRAME: usize = super::FRAME;
/// STFT FFT size (40 ms @ 16 kHz, 50% overlap).
pub const FFT_SIZE: usize = FRAME * 2;
/// Number of non-negative frequency bins (`0..=320`, DC..=8000 Hz @ 25 Hz/bin).
pub const NUM_BINS: usize = FFT_SIZE / 2 + 1;
/// Number of psychoacoustic ERB/Bark sub-bands partitioning `0..=320`.
pub const NUM_BANDS: usize = 28;

/// Post-playback tail duration in 20 ms frames (`18 * 20 ms = 360 ms`).
const TAIL_FRAMES: u8 = 18;
/// Final tail frames over which gains smoothly blend back to `1.0`.
const RAMP_FRAMES: u8 = 4;

/// Minimum spectral gain (`-36.5 dB` suppression floor) for full-duplex S2S uplink.
const G_MIN: f32 = 0.015;
/// Gentler minimum spectral gain (`-24.4 dB` suppression floor) for Zipformer KWS,
/// Silero VAD, and half-duplex playback uplink (Issue #13 RC-2): adds ~24 dB of
/// residual music/reverb/harmonic suppression on top of SpeexDSP linear AEC without
/// over-suppressing speech consonants or musical-noise gating.
pub const G_MIN_KWS: f32 = 0.06;
/// Decision-directed a priori SNR smoothing (fast 1st-frame attack, smooth release).
const ALPHA_DD: f32 = 0.55;
/// Spectral over-subtraction factor (`+2.2 dB`).
const OVER_SUB: f32 = 1.65;
/// Late room reverb power decay per 20 ms frame (~132 ms power time constant).
const ALPHA_REVERB: f32 = 0.86;
/// Late room reverberation (>160 ms) coupling relative to direct residual echo power
/// (`-1.2 dB`), preventing `e_tail` from acting as a 0-dB syllable peak-hold over direct echo
/// while still covering realistic room reverb tails (`-6..-15 dB` below direct residual).
const REVERB_COUPLING: f32 = 0.75;

/// Linear leakage coupling clamp (`-22.2 dB .. +1.8 dB`).
/// Lower floor tracks real 20–26 dB Dot2/LX06 MDF ERLE without creating a blind
/// suppression wall over far-field (`-30 dBFS`) human speech, while adapting up to
/// `LAMBDA_MAX` whenever MDF ERLE is worse.
const LAMBDA_MIN: f32 = 0.006;
const LAMBDA_MAX: f32 = 1.5;

/// Scale-invariant `x -> e` coupling clamps (relative to broadband `H_pre_x`).
const CX_MIN_REL: f32 = 0.002;
const CX_MAX_REL: f32 = 2.0;
/// Physical bounds on acoustic path power gain `H_pre_x` (`-20 dB .. +16 dB`).
const H_PRE_X_MAX: f32 = 40.0;
/// Conservative cap on cold-start `H_pre_x` initialization when `y_hat` is absent (`+14 dB`).
const H_COLD_INIT_MAX: f32 = 25.0;
/// Cold-start coverage multiplier when MDF has not yet adapted.
const COLD_START_FACTOR: f32 = 2.5;

/// Nominal nonlinear 2nd/3rd harmonic bleed gains relative to Parseval-normalized source
/// acoustic echo power (`-20 dB` / `-23 dB`), scaled online by adaptive `nl_gain`.
const ALPHA_H2: f32 = 0.010;
const ALPHA_H3: f32 = 0.005;
/// Adaptive nonlinear harmonic/IMD scale clamps (`-8.2 dB .. +6.0 dB` around nominal).
const NL_GAIN_MIN: f32 = 0.15;
const NL_GAIN_MAX: f32 = 4.0;

/// Activity thresholds in normalized power (`1.0 == 0 dBFS`).
const X_ACTIVE_THRESH: f32 = 1e-6; // -60 dBFS
const Y_ACTIVE_THRESH: f32 = 1e-6; // -60 dBFS
const EPS: f32 = 1e-12;

/// Comfort noise power bounds (`-90 dBFS .. -75 dBFS`, strictly `<= -68 dBFS`).
const CNI_MIN_POWER: f32 = 1e-9; // -90 dBFS
const CNI_MAX_POWER: f32 = 3.162_278e-8; // -75 dBFS
/// Room noise floor tracker bounds (`-100 dBFS .. -55 dBFS`).
const NOISE_FLOOR_MIN_VAR: f32 = 1e-10;
const NOISE_FLOOR_MAX_VAR: f32 = 3.162_278e-6;

/// Exact power-of-2 conversion factor `1 / 32768.0` (exact exponent shift, zero mantissa loss).
const INV_I16: f32 = 1.0 / 32768.0;
const SCALE_I16: f32 = 32768.0;
/// `sqrt(3)` to give uniform `[-1, 1]` PRNG samples exact unit variance.
const SQRT_3: f32 = 1.732_050_8;

/// 28 psychoacoustic ERB/Bark band bin boundaries `[start, end)` covering bins `0..321`
/// (25 Hz/bin: 75–100 Hz resolution across 0–725 Hz, 125–175 Hz across 750–1650 Hz,
/// smoothly widening to ~700 Hz at 7–8 kHz).
const BAND_EDGES: [usize; NUM_BANDS + 1] = [
    0, 3, 6, 9, 12, 15, 18, 22, 26, 30, 35, 40, 46, 52, 59, 67, 76, 86, 98, 112, 128, 146, 166,
    188, 212, 238, 266, 294, 321,
];

/// Broadband nonlinear intermodulation (IMD) floor profile per ERB band, multiplied
/// by the low/mid acoustic echo power (`100 Hz .. 2000 Hz`) and adaptive `nl_gain`.
/// At nominal `nl_gain = 1.0`, per-band IMD sits ~`-51 dBFS` at `-18 dBFS` pre-mic (catching
/// `-42 dBFS` small-speaker harmonics/IMD on frame 0); on clean speakers `nl_gain` adapts down
/// toward `0.15` (`-59 dBFS`/band), preserving `-30 dBFS` far-field broadband human speech.
/// Band 0 (`0..50 Hz`) carries zero human speech and strongly suppresses speaker DC/excursion thump.
const NL_IMD_PROFILE: [f32; NUM_BANDS] = [
    0.0450, 0.00045, 0.00050, 0.00055, 0.00055, 0.00055, 0.00055, 0.00055, 0.00055, 0.00055,
    0.00055, 0.00055, 0.00055, 0.00055, 0.00050, 0.00050, 0.00045, 0.00045, 0.00040, 0.00038,
    0.00035, 0.00032, 0.00028, 0.00024, 0.00020, 0.00016, 0.00012, 0.00010,
];

extern "C" {
    fn spx_fft_init(size: c_int) -> *mut c_void;
    fn spx_fft_destroy(table: *mut c_void);
    fn spx_fft(table: *mut c_void, input: *const f32, output: *mut f32);
    fn spx_ifft(table: *mut c_void, input: *const f32, output: *mut f32);
}

/// Safe RAII wrapper over SpeexDSP's vendored floating-point real FFT (`spx_fft_*` / `kiss_fftr`).
///
/// Packed half-complex layout for even `N`:
/// - `spec[0] = DC` (real)
/// - `spec[2*k - 1] = Re(k)`, `spec[2*k] = Im(k)` for `k = 1..N/2`
/// - `spec[N - 1] = Nyquist` (real)
///
/// Forward transform scales by `1/N`; inverse transform is unscaled so `inverse(forward(x)) ≈ x`.
pub struct RealFft {
    table: *mut c_void,
    size: usize,
}

unsafe impl Send for RealFft {}

impl RealFft {
    pub fn new(size: usize) -> Self {
        assert!(
            size > 0 && size <= i32::MAX as usize && size.is_multiple_of(2),
            "RealFft size must be positive, even, and fit in c_int"
        );
        let table = unsafe { spx_fft_init(size as c_int) };
        assert!(!table.is_null(), "spx_fft_init({size}) failed");
        Self { table, size }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Real-to-packed-half-complex forward FFT (`output` must not alias `input`).
    /// Takes `&mut self` because SpeexDSP's `kiss_fftr_state` uses internal scratch `tmpbuf`.
    pub fn forward(&mut self, input: &[f32], output: &mut [f32]) {
        assert_eq!(input.len(), self.size, "RealFft forward input length");
        assert_eq!(output.len(), self.size, "RealFft forward output length");
        unsafe {
            spx_fft(self.table, input.as_ptr(), output.as_mut_ptr());
        }
    }

    /// Packed-half-complex-to-real inverse FFT (`output` must not alias `input`).
    /// Takes `&mut self` because SpeexDSP's `kiss_fftr_state` uses internal scratch `tmpbuf`.
    pub fn inverse(&mut self, input: &[f32], output: &mut [f32]) {
        assert_eq!(input.len(), self.size, "RealFft inverse input length");
        assert_eq!(output.len(), self.size, "RealFft inverse output length");
        unsafe {
            spx_ifft(self.table, input.as_ptr(), output.as_mut_ptr());
        }
    }
}

impl Drop for RealFft {
    fn drop(&mut self) {
        unsafe {
            spx_fft_destroy(self.table);
        }
    }
}

/// Per-block diagnostic summary returned by [`ResidualEchoSuppressor::process_block`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ResStats {
    pub active: bool,
    pub pre_db: f32,
    pub lin_db: f32,
    pub res_db: f32,
    pub ref_db: f32,
    pub erle_total_db: f32,
    pub avg_gain_db: f32,
    pub fft_calls: u32,
}

/// Single-channel STFT-ERB residual echo suppressor.
pub struct ResidualEchoSuppressor {
    fft: RealFft,
    window: [f32; FFT_SIZE],
    /// Precomputed Parseval bin-weight sums per band (`1` for DC/Nyquist, `2` for interior bins).
    band_weight_sum: [f32; NUM_BANDS],
    total_bin_weight: f32,

    // 20 ms input history & 50% overlap-add synthesis tails (exact 20 ms constant delay).
    prev_e: [f32; FRAME],
    prev_y: [f32; FRAME],
    prev_x: [f32; FRAME],
    ola_tail: [f32; FRAME],
    ola_tail_kws: [f32; FRAME],

    // Active / idle passthrough state.
    was_active: bool,
    s2s_ola_primed: bool,
    kws_ola_primed: bool,
    tail_frames_left: u8,
    prev_degraded: bool,

    // Acoustic path & residual echo model states.
    h_pre_x: f32,
    h_initialized: bool,
    mdf_converged: bool,
    converged_frames: u32,
    nl_gain: [f32; NUM_BANDS],
    lambda: [f32; NUM_BANDS],
    c_x: [f32; NUM_BANDS],
    e_tail: [f32; NUM_BANDS],

    // Decision-directed Wiener gain memory.
    g_prev: [f32; NUM_BANDS],
    b_e_prev: [f32; NUM_BANDS],
    b_x_prev: [f32; NUM_BANDS],
    r_echo_prev: [f32; NUM_BANDS],

    // Room noise floor & deterministic comfort-noise PRNG.
    idle_noise_var: f32,
    idle_noise_init: bool,
    n_floor: [f32; NUM_BANDS],
    n_floor_init: bool,
    prng_state: u32,

    // Zero-allocation scratch buffers reused on every active 20 ms frame.
    win_buf: [f32; FFT_SIZE],
    spec_e: [f32; FFT_SIZE],
    spec_kws: [f32; FFT_SIZE],
    spec_y: [f32; FFT_SIZE],
    spec_x: [f32; FFT_SIZE],
    time_out: [f32; FFT_SIZE],
    p_src: [f32; NUM_BINS],

    // Cumulative FFT counter for verification / telemetry.
    total_fft_calls: u64,
}

impl Default for ResidualEchoSuppressor {
    fn default() -> Self {
        Self::new()
    }
}

impl ResidualEchoSuppressor {
    pub fn new() -> Self {
        let mut window = [0.0f32; FFT_SIZE];
        let step = 2.0 * std::f32::consts::PI / (FFT_SIZE as f32);
        for (n, w) in window.iter_mut().enumerate() {
            *w = (0.5 * (1.0 - (step * n as f32).cos())).sqrt();
        }
        let mut band_weight_sum = [0.0f32; NUM_BANDS];
        let mut total_bin_weight = 0.0f32;
        for b in 0..NUM_BANDS {
            let mut wsum = 0.0f32;
            for k in BAND_EDGES[b]..BAND_EDGES[b + 1] {
                wsum += bin_weight(k);
            }
            band_weight_sum[b] = wsum;
            total_bin_weight += wsum;
        }
        let mut s = Self {
            fft: RealFft::new(FFT_SIZE),
            window,
            band_weight_sum,
            total_bin_weight,
            prev_e: [0.0; FRAME],
            prev_y: [0.0; FRAME],
            prev_x: [0.0; FRAME],
            ola_tail: [0.0; FRAME],
            ola_tail_kws: [0.0; FRAME],
            was_active: false,
            s2s_ola_primed: false,
            kws_ola_primed: false,
            tail_frames_left: 0,
            prev_degraded: false,
            h_pre_x: 1.0,
            h_initialized: false,
            mdf_converged: false,
            converged_frames: 0,
            nl_gain: [1.0; NUM_BANDS],
            lambda: [0.04; NUM_BANDS],
            c_x: [0.04; NUM_BANDS],
            e_tail: [0.0; NUM_BANDS],
            g_prev: [1.0; NUM_BANDS],
            b_e_prev: [0.0; NUM_BANDS],
            b_x_prev: [0.0; NUM_BANDS],
            r_echo_prev: [0.0; NUM_BANDS],
            idle_noise_var: NOISE_FLOOR_MIN_VAR,
            idle_noise_init: false,
            n_floor: [0.0; NUM_BANDS],
            n_floor_init: false,
            prng_state: 0x1234_5678,
            win_buf: [0.0; FFT_SIZE],
            spec_e: [0.0; FFT_SIZE],
            spec_kws: [0.0; FFT_SIZE],
            spec_y: [0.0; FFT_SIZE],
            spec_x: [0.0; FFT_SIZE],
            time_out: [0.0; FFT_SIZE],
            p_src: [0.0; NUM_BINS],
            total_fft_calls: 0,
        };
        s.seed_band_noise_floor(NOISE_FLOOR_MIN_VAR);
        s
    }

    /// Whether the suppressor is currently in active STFT mode or draining its tail.
    pub fn is_active(&self) -> bool {
        self.was_active || self.tail_frames_left > 0
    }

    /// Total forward + inverse FFT invocations executed since construction or reset.
    pub fn total_fft_calls(&self) -> u64 {
        self.total_fft_calls
    }

    /// Reset all STFT, overlap-add, and adaptive echo model state (e.g. on capture discontinuity).
    pub fn reset(&mut self) {
        self.prev_e.fill(0.0);
        self.prev_y.fill(0.0);
        self.prev_x.fill(0.0);
        self.ola_tail.fill(0.0);
        self.ola_tail_kws.fill(0.0);
        self.was_active = false;
        self.s2s_ola_primed = false;
        self.kws_ola_primed = false;
        self.tail_frames_left = 0;
        self.prev_degraded = false;
        self.h_pre_x = 1.0;
        self.h_initialized = false;
        self.mdf_converged = false;
        self.converged_frames = 0;
        self.nl_gain.fill(1.0);
        self.lambda.fill(0.04);
        self.c_x.fill(0.04);
        self.e_tail.fill(0.0);
        self.g_prev.fill(1.0);
        self.b_e_prev.fill(0.0);
        self.b_x_prev.fill(0.0);
        self.r_echo_prev.fill(0.0);
        self.idle_noise_var = NOISE_FLOOR_MIN_VAR;
        self.idle_noise_init = false;
        self.n_floor_init = false;
        self.seed_band_noise_floor(NOISE_FLOOR_MIN_VAR);
    }

    /// Process one capture block (any positive multiple of `FRAME = 320`, e.g. 1280 = 80 ms)
    /// in place on `fused`.
    ///
    /// - `fused`: post-linear-AEC fused mono PCM (modified in place with 20 ms constant delay).
    /// - `pre_mic`: pre-linear-AEC array-fused mono PCM (aligned 0-sample with `fused`).
    /// - `ref_blk`: hardware-aligned cleaned playback reference PCM.
    /// - `play_any`: true while any playback channel is live on the speaker.
    /// - `echo_healthy`: true when reference lock and echo-path health are verified `Healthy`.
    pub fn process_block(
        &mut self,
        fused: &mut [i16],
        pre_mic: &[i16],
        ref_blk: &[i16],
        play_any: bool,
        echo_healthy: bool,
    ) -> ResStats {
        assert_eq!(
            fused.len(),
            pre_mic.len(),
            "RES fused/pre_mic length mismatch"
        );
        assert_eq!(
            fused.len(),
            ref_blk.len(),
            "RES fused/ref_blk length mismatch"
        );
        assert!(
            fused.len().is_multiple_of(FRAME),
            "RES block length {} must be a multiple of {}",
            fused.len(),
            FRAME
        );
        let n = fused.len();
        if n == 0 {
            return ResStats::default();
        }

        let mut pre_sq = 0.0f64;
        let mut lin_sq = 0.0f64;
        let mut res_sq = 0.0f64;
        let mut ref_sq = 0.0f64;
        let mut gain_db_sum = 0.0f32;
        let mut active_frames = 0u32;
        let mut fft_calls = 0u32;

        for off in (0..n).step_by(FRAME) {
            let f_slice = &mut fused[off..off + FRAME];
            let p_slice = &pre_mic[off..off + FRAME];
            let r_slice = &ref_blk[off..off + FRAME];
            for i in 0..FRAME {
                let pf = p_slice[i] as f64 * INV_I16 as f64;
                let lf = f_slice[i] as f64 * INV_I16 as f64;
                let rf = r_slice[i] as f64 * INV_I16 as f64;
                pre_sq += pf * pf;
                lin_sq += lf * lf;
                ref_sq += rf * rf;
            }
            let (is_act, avg_gain_db, frame_ffts) =
                self.process_frame(f_slice, p_slice, r_slice, play_any, echo_healthy);
            if is_act {
                active_frames += 1;
                gain_db_sum += avg_gain_db;
            }
            fft_calls += frame_ffts;
            for &s in f_slice.iter() {
                let sf = s as f64 * INV_I16 as f64;
                res_sq += sf * sf;
            }
        }

        let inv_n = 1.0 / n as f64;
        let pre_db = power_to_dbfs(pre_sq * inv_n);
        let lin_db = power_to_dbfs(lin_sq * inv_n);
        let res_db = power_to_dbfs(res_sq * inv_n);
        let ref_db = power_to_dbfs(ref_sq * inv_n);
        let erle_total_db = if pre_db.is_finite() && res_db.is_finite() {
            pre_db - res_db
        } else {
            0.0
        };
        let avg_gain_db = if active_frames > 0 {
            gain_db_sum / active_frames as f32
        } else {
            0.0
        };

        ResStats {
            active: active_frames > 0,
            pre_db,
            lin_db,
            res_db,
            ref_db,
            erle_total_db,
            avg_gain_db,
            fft_calls,
        }
    }

    /// Process one capture block with a single shared forward FFT pass (Issue #13 RC-2),
    /// producing:
    /// - `kws_out`: post-RES audio for Zipformer KWS, Silero VAD, and half-duplex
    ///   playback uplink (`G_MIN_KWS` gentle floor; passes through un-muted on
    ///   degraded reference so KWS never goes deaf while echo guard handles veto);
    /// - `s2s_out` (optional, when `duplex_full`): strict full-duplex S2S uplink
    ///   (`G_MIN` `-36.5 dB` floor; fails closed on degraded reference).
    ///
    /// Preserves 0%-CPU bit-exact idle passthrough (`fft_calls == 0`) when
    /// `!play_any && tail_frames_left == 0`, and allows seamless half <-> full
    /// duplex toggling without calling `reset()`.
    #[allow(clippy::too_many_arguments)]
    pub fn process_block_dual(
        &mut self,
        fused: &[i16],
        pre_mic: &[i16],
        ref_blk: &[i16],
        play_any: bool,
        echo_healthy: bool,
        kws_out: &mut [i16],
        mut s2s_out: Option<&mut [i16]>,
    ) -> ResStats {
        assert_eq!(
            fused.len(),
            pre_mic.len(),
            "RES fused/pre_mic length mismatch"
        );
        assert_eq!(
            fused.len(),
            ref_blk.len(),
            "RES fused/ref_blk length mismatch"
        );
        assert_eq!(
            fused.len(),
            kws_out.len(),
            "RES fused/kws_out length mismatch"
        );
        if let Some(s2s) = s2s_out.as_deref() {
            assert_eq!(fused.len(), s2s.len(), "RES fused/s2s_out length mismatch");
        }
        assert!(
            fused.len().is_multiple_of(FRAME),
            "RES block length {} must be a multiple of {}",
            fused.len(),
            FRAME
        );
        let n = fused.len();
        if n == 0 {
            return ResStats::default();
        }

        let mut pre_sq = 0.0f64;
        let mut lin_sq = 0.0f64;
        let mut res_sq = 0.0f64;
        let mut ref_sq = 0.0f64;
        let mut gain_db_sum = 0.0f32;
        let mut active_frames = 0u32;
        let mut fft_calls = 0u32;

        for off in (0..n).step_by(FRAME) {
            let f_slice = &fused[off..off + FRAME];
            let p_slice = &pre_mic[off..off + FRAME];
            let r_slice = &ref_blk[off..off + FRAME];
            let k_slice = &mut kws_out[off..off + FRAME];
            for i in 0..FRAME {
                let pf = p_slice[i] as f64 * INV_I16 as f64;
                let lf = f_slice[i] as f64 * INV_I16 as f64;
                let rf = r_slice[i] as f64 * INV_I16 as f64;
                pre_sq += pf * pf;
                lin_sq += lf * lf;
                ref_sq += rf * rf;
            }
            let (is_act, avg_gain_db, frame_ffts) = match s2s_out.as_deref_mut() {
                Some(s2s_all) => {
                    let s_slice = &mut s2s_all[off..off + FRAME];
                    let res = self.process_frame_core(
                        f_slice,
                        p_slice,
                        r_slice,
                        play_any,
                        echo_healthy,
                        Some(k_slice),
                        Some(s_slice),
                    );
                    for &s in s_slice.iter() {
                        let sf = s as f64 * INV_I16 as f64;
                        res_sq += sf * sf;
                    }
                    res
                }
                None => {
                    let res = self.process_frame_core(
                        f_slice,
                        p_slice,
                        r_slice,
                        play_any,
                        echo_healthy,
                        Some(k_slice),
                        None,
                    );
                    for &s in k_slice.iter() {
                        let sf = s as f64 * INV_I16 as f64;
                        res_sq += sf * sf;
                    }
                    res
                }
            };
            if is_act {
                active_frames += 1;
                gain_db_sum += avg_gain_db;
            }
            fft_calls += frame_ffts;
        }

        let inv_n = 1.0 / n as f64;
        let pre_db = power_to_dbfs(pre_sq * inv_n);
        let lin_db = power_to_dbfs(lin_sq * inv_n);
        let res_db = power_to_dbfs(res_sq * inv_n);
        let ref_db = power_to_dbfs(ref_sq * inv_n);
        let erle_total_db = if pre_db.is_finite() && res_db.is_finite() {
            pre_db - res_db
        } else {
            0.0
        };
        let avg_gain_db = if active_frames > 0 {
            gain_db_sum / active_frames as f32
        } else {
            0.0
        };

        ResStats {
            active: active_frames > 0,
            pre_db,
            lin_db,
            res_db,
            ref_db,
            erle_total_db,
            avg_gain_db,
            fft_calls,
        }
    }

    /// Process a single 20 ms (`320`-sample) frame in place on `fused`.
    /// Returns `(active, avg_gain_db, fft_calls)`.
    pub fn process_frame(
        &mut self,
        fused: &mut [i16],
        pre_mic: &[i16],
        ref_blk: &[i16],
        play_any: bool,
        echo_healthy: bool,
    ) -> (bool, f32, u32) {
        assert_eq!(fused.len(), FRAME, "RES fused frame length");
        let mut fused_in = [0i16; FRAME];
        fused_in.copy_from_slice(fused);
        self.process_frame_core(
            &fused_in,
            pre_mic,
            ref_blk,
            play_any,
            echo_healthy,
            None,
            Some(fused),
        )
    }

    /// Shared single-forward-FFT STFT-ERB core supporting S2S-only (`process_frame`),
    /// KWS-only (half-duplex), and simultaneous KWS + S2S (full-duplex) synthesis.
    #[allow(clippy::too_many_arguments)]
    fn process_frame_core(
        &mut self,
        fused_in: &[i16],
        pre_mic: &[i16],
        ref_blk: &[i16],
        play_any: bool,
        echo_healthy: bool,
        kws_out: Option<&mut [i16]>,
        s2s_out: Option<&mut [i16]>,
    ) -> (bool, f32, u32) {
        assert_eq!(fused_in.len(), FRAME, "RES fused frame length");
        assert_eq!(pre_mic.len(), FRAME, "RES pre_mic frame length");
        assert_eq!(ref_blk.len(), FRAME, "RES ref_blk frame length");
        if let Some(k) = kws_out.as_deref() {
            assert_eq!(k.len(), FRAME, "RES kws_out frame length");
        }
        if let Some(s) = s2s_out.as_deref() {
            assert_eq!(s.len(), FRAME, "RES s2s_out frame length");
        }

        // Decode incoming frame to normalized f32 [-1.0, 1.0) on stack (zero heap alloc).
        let mut e_in = [0.0f32; FRAME];
        let mut y_in = [0.0f32; FRAME];
        let mut x_in = [0.0f32; FRAME];
        for i in 0..FRAME {
            let e = fused_in[i] as f32 * INV_I16;
            let p = pre_mic[i] as f32 * INV_I16;
            e_in[i] = e;
            y_in[i] = p - e;
            x_in[i] = ref_blk[i] as f32 * INV_I16;
        }

        if play_any {
            self.tail_frames_left = TAIL_FRAMES;
        } else if self.tail_frames_left > 0 {
            self.tail_frames_left -= 1;
        }
        let active = play_any || self.tail_frames_left > 0;

        if !active {
            if self.was_active {
                // Exact unity-gain synthesis handoff (`ola_tail[k] + w[k]^2 * prev_e[k]`)
                // produces a C1-continuous, click-free exit back to bit-exact idle passthrough
                // without needing an FFT.
                if let Some(kws) = kws_out {
                    let tail = if self.kws_ola_primed {
                        &self.ola_tail_kws
                    } else {
                        &self.ola_tail
                    };
                    for k in 0..FRAME {
                        let w = self.window[k];
                        kws[k] = f32_to_i16(tail[k] + w * w * self.prev_e[k]);
                    }
                }
                if let Some(s2s) = s2s_out {
                    let tail = if self.s2s_ola_primed {
                        &self.ola_tail
                    } else {
                        &self.ola_tail_kws
                    };
                    for k in 0..FRAME {
                        let w = self.window[k];
                        s2s[k] = f32_to_i16(tail[k] + w * w * self.prev_e[k]);
                    }
                }
                self.was_active = false;
                self.s2s_ola_primed = false;
                self.kws_ola_primed = false;
                self.prev_degraded = false;
                self.ola_tail.fill(0.0);
                self.ola_tail_kws.fill(0.0);
                self.e_tail.fill(0.0);
                self.b_x_prev.fill(0.0);
                self.g_prev.fill(1.0);
            } else {
                // 0%-CPU bit-exact idle passthrough (exact 20 ms constant delay).
                if let Some(kws) = kws_out {
                    for k in 0..FRAME {
                        kws[k] = f32_to_i16(self.prev_e[k]);
                    }
                }
                if let Some(s2s) = s2s_out {
                    for k in 0..FRAME {
                        s2s[k] = f32_to_i16(self.prev_e[k]);
                    }
                }
            }
            self.update_idle_noise_estimate();
            self.prev_e = e_in;
            self.prev_y = y_in;
            self.prev_x = x_in;
            return (false, 0.0, 0);
        }

        // Transition `!was_active -> active`: prime OLA tails so unity-gain reconstruction
        // sums to `prev_e` identically (`w[320+k]^2 + w[k]^2 == 1.0`, zero click).
        if !self.was_active {
            for k in 0..FRAME {
                let w_hi = self.window[FRAME + k];
                let primed = self.prev_e[k] * w_hi * w_hi;
                self.ola_tail[k] = primed;
                self.ola_tail_kws[k] = primed;
            }
            if !self.n_floor_init {
                self.seed_band_noise_floor(self.idle_noise_var);
            }
            self.s2s_ola_primed = true;
            self.kws_ola_primed = true;
            self.was_active = true;
        }

        // 1. Windowed 640-pt forward real FFTs for E, Y_hat, X (3 forward FFTs).
        for i in 0..FRAME {
            self.win_buf[i] = self.prev_e[i] * self.window[i];
            self.win_buf[FRAME + i] = e_in[i] * self.window[FRAME + i];
        }
        self.fft.forward(&self.win_buf, &mut self.spec_e);

        for i in 0..FRAME {
            self.win_buf[i] = self.prev_y[i] * self.window[i];
            self.win_buf[FRAME + i] = y_in[i] * self.window[FRAME + i];
        }
        self.fft.forward(&self.win_buf, &mut self.spec_y);

        for i in 0..FRAME {
            self.win_buf[i] = self.prev_x[i] * self.window[i];
            self.win_buf[FRAME + i] = x_in[i] * self.window[FRAME + i];
        }
        self.fft.forward(&self.win_buf, &mut self.spec_x);

        // 2. Per-band Parseval-weighted powers for E, Y, X and total acoustic pre-mic power.
        let mut b_e = [0.0f32; NUM_BANDS];
        let mut b_y = [0.0f32; NUM_BANDS];
        let mut b_x = [0.0f32; NUM_BANDS];
        let mut total_e = 0.0f32;
        let mut total_y = 0.0f32;
        let mut total_x = 0.0f32;

        for b in 0..NUM_BANDS {
            let mut se = 0.0f32;
            let mut sy = 0.0f32;
            let mut sx = 0.0f32;
            for k in BAND_EDGES[b]..BAND_EDGES[b + 1] {
                let w = bin_weight(k);
                se += w * bin_power(&self.spec_e, k);
                sy += w * bin_power(&self.spec_y, k);
                sx += w * bin_power(&self.spec_x, k);
            }
            b_e[b] = se;
            b_y[b] = sy;
            b_x[b] = sx;
            total_e += se;
            total_y += sy;
            total_x += sx;
        }
        let total_pre = total_e + total_y;

        // 3. Scale-invariant broadband acoustic gain H_pre_x and cold-start detection.
        //    Handles Dot2 (ref ~ -15.6 dBFS) and LX06 (ref ~ -26 dBFS) identically with
        //    zero hardcoded reference offset.
        //    Crucially, `y_hat` is the linear MDF filter output (`W^T * x`), so near-end
        //    speech cannot inflate `hy = total_y / total_x`. Using `hy` whenever `y_hat` is
        //    active prevents simultaneous user speech on TTS onset from poisoning `H_pre_x`
        //    and allows abrupt speaker volume step-ups to track upward without deadlocking.
        let hy_opt = if echo_healthy && total_x > X_ACTIVE_THRESH && total_y > Y_ACTIVE_THRESH {
            Some((total_y / total_x).clamp(0.01, H_PRE_X_MAX))
        } else {
            None
        };
        if echo_healthy && total_x > X_ACTIVE_THRESH && total_pre > X_ACTIVE_THRESH {
            if !self.h_initialized {
                let (init_h, init_cx) = if let Some(hy) = hy_opt {
                    let h = if total_y >= 0.25 * total_e {
                        (total_pre / total_x).clamp(0.01, (2.0 * hy).min(H_PRE_X_MAX))
                    } else {
                        // MDF already adapted (`y_hat` active) while `e` is much larger than `y`:
                        // user is already speaking at playback onset — trust `hy`, not `pre / x`.
                        hy
                    };
                    (h, 0.015 * h)
                } else {
                    // True cold start (`y_hat ≈ 0`): cap physically at +14 dB.
                    let h = (total_pre / total_x).clamp(0.01, H_COLD_INIT_MAX);
                    (h, h)
                };
                self.h_pre_x = init_h;
                self.h_initialized = true;
                self.c_x.fill(init_cx);
            }
            // Latch MDF convergence once `y_hat` demonstrates real linear echo cancellation.
            if total_y >= 0.5 * total_e && total_y >= 0.15 * self.h_pre_x * total_x {
                self.converged_frames = self.converged_frames.saturating_add(1);
                if self.converged_frames >= 3 {
                    self.mdf_converged = true;
                }
            }
        }

        // True cold start: MDF has not yet converged AND `y_hat` is near-zero relative to
        // both `e` and the expected echo power `H_pre_x * total_x`. Distinguishes an
        // unadapted filter (`y_hat ≈ 0`) from a warm filter during loud double-talk.
        let cold_start = echo_healthy
            && !self.mdf_converged
            && total_x > X_ACTIVE_THRESH
            && total_y < 0.05 * total_e
            && total_y < 0.05 * self.h_pre_x * total_x;

        // 4. Nonlinear harmonic source spectrum (2nd/3rd harmonics + low/mid IMD bleed).
        //    Driven by max(P_y[k], 0.5 * H_pre_x * P_x[k]) so it is scale-invariant and
        //    covers harmonics at frequencies where B_x[b] and B_y[b] themselves are quiet.
        let h_scale = 0.5 * self.h_pre_x;
        let mut e_lowmid = 0.0f32;
        for k in 0..NUM_BINS {
            let py = bin_power(&self.spec_y, k);
            let px = bin_power(&self.spec_x, k);
            let ps = py.max(h_scale * px);
            self.p_src[k] = ps;
            // Low/mid speaker excursion driver: 100 Hz .. 2000 Hz (bins 4..80).
            if (4..80).contains(&k) {
                e_lowmid += bin_weight(k) * ps;
            }
        }

        // Parseval-normalized 2nd (multiplicity 2) and 3rd (multiplicity 3) harmonic powers.
        let mut b_h2 = [0.0f32; NUM_BANDS];
        let mut b_h3 = [0.0f32; NUM_BANDS];
        for b in 0..NUM_BANDS {
            let mut sh2 = 0.0f32;
            let mut sh3 = 0.0f32;
            for k in BAND_EDGES[b]..BAND_EDGES[b + 1] {
                let w = bin_weight(k);
                if k >= 2 {
                    sh2 += w * 0.5 * (self.p_src[k / 2] + self.p_src[k.div_ceil(2)]);
                }
                if k >= 3 {
                    sh3 += w * self.p_src[(k + 1) / 3];
                }
            }
            b_h2[b] = 0.5 * sh2;
            b_h3[b] = (1.0 / 3.0) * sh3;
        }

        // 5. Three-term per-band residual echo prediction R_echo[b].
        let mut r_echo = [0.0f32; NUM_BANDS];
        let mut r_lin_arr = [0.0f32; NUM_BANDS];
        let mut r_harm_unit = [0.0f32; NUM_BANDS];
        let mut r_harm_arr = [0.0f32; NUM_BANDS];
        let mut total_r_echo = 0.0f32;
        let mut total_n_floor = 0.0f32;
        for b in 0..NUM_BANDS {
            let r_lin = self.lambda[b] * b_y[b];
            r_lin_arr[b] = r_lin;
            // Delay-tolerant reference power absorbs 10–20 ms acoustic delay between `x` and mic.
            let bx_x = b_x[b].max(0.5 * self.b_x_prev[b]);
            let r_x = self.c_x[b] * bx_x;
            let r_cold = if cold_start {
                let bx_cold = b_x[b].max(0.75 * self.b_x_prev[b]);
                COLD_START_FACTOR * self.h_pre_x * bx_cold
            } else {
                0.0
            };
            let harm_u = ALPHA_H2 * b_h2[b] + ALPHA_H3 * b_h3[b] + NL_IMD_PROFILE[b] * e_lowmid;
            r_harm_unit[b] = harm_u;
            let r_harm = self.nl_gain[b] * harm_u;
            r_harm_arr[b] = r_harm;
            // Take max(r_lin, r_x, r_cold) so linear residual is not double-counted across `y` and `x`,
            // then add nonlinear harmonic/IMD bleed on top.
            let r_inst = r_lin.max(r_x).max(r_cold) + r_harm;

            // Asymmetric attack / exponential release for late room reverberation tail
            // (frozen while echo path is degraded so coasted zero refs don't drain it).
            if echo_healthy || !play_any {
                let r_rev_in = REVERB_COUPLING * r_inst;
                if r_rev_in > self.e_tail[b] {
                    self.e_tail[b] = 0.5 * self.e_tail[b] + 0.5 * r_rev_in;
                } else {
                    self.e_tail[b] =
                        ALPHA_REVERB * self.e_tail[b] + (1.0 - ALPHA_REVERB) * r_rev_in;
                }
            }

            let pred = r_inst.max(self.e_tail[b]);
            r_echo[b] = pred;
            total_r_echo += pred;
            total_n_floor += self.n_floor[b];
        }

        // 6. Per-band & frame-level double-talk detection (freezes upward model adaptation
        //    so near-end speech is NEVER absorbed into lambda[b], c_x[b], nl_gain, or H_pre_x).
        let mut band_speech = [false; NUM_BANDS];
        let mut dt_bands = 0usize;
        for b in 0..NUM_BANDS {
            let denom = OVER_SUB * r_echo[b] + self.n_floor[b] + EPS;
            if b_e[b] > 1.5 * denom {
                band_speech[b] = true;
                dt_bands += 1;
            }
        }
        let frame_dt = !cold_start
            && (dt_bands >= 3 || total_e > 2.5 * (OVER_SUB * total_r_echo + total_n_floor + EPS));

        // 7. Conservative online adaptation (ONLY when reference is verified healthy).
        if echo_healthy {
            if total_x > X_ACTIVE_THRESH {
                if let Some(hy) = hy_opt {
                    if hy > self.h_pre_x {
                        // `y_hat` is double-talk-free: always track upward if speaker volume
                        // jumped, preventing `frame_dt` deadlocks after a volume step-up.
                        self.h_pre_x = 0.80 * self.h_pre_x + 0.20 * hy;
                    } else if !frame_dt {
                        let inst_h = (total_pre / total_x).clamp(0.01, (2.0 * hy).min(H_PRE_X_MAX));
                        let alpha_h = if inst_h < self.h_pre_x { 0.88 } else { 0.95 };
                        self.h_pre_x = alpha_h * self.h_pre_x + (1.0 - alpha_h) * inst_h;
                    }
                } else if cold_start && total_pre > X_ACTIVE_THRESH {
                    // Cold start (`y_hat ≈ 0`): fast upward warmup covers partial frame-0
                    // overlap from 10–15 ms speaker-to-mic acoustic delay.
                    let inst_h = (total_pre / total_x).clamp(0.01, H_COLD_INIT_MAX);
                    let alpha_h = if inst_h > self.h_pre_x { 0.65 } else { 0.90 };
                    self.h_pre_x = alpha_h * self.h_pre_x + (1.0 - alpha_h) * inst_h;
                }
            }

            let cx_lo = CX_MIN_REL * self.h_pre_x;
            let cx_hi = CX_MAX_REL * self.h_pre_x;

            for b in 0..NUM_BANDS {
                if !band_speech[b] && !frame_dt {
                    if b_y[b] > Y_ACTIVE_THRESH {
                        // Subtract modeled nonlinear harmonic floor so `lambda[b]` tracks linear
                        // leakage only without double-counting `r_harm` into `r_lin + r_harm`.
                        let lin_obs = (b_e[b] - r_harm_arr[b]).max(0.0);
                        let inst_lam = (lin_obs / b_y[b]).clamp(LAMBDA_MIN, LAMBDA_MAX);
                        let a = if inst_lam < self.lambda[b] {
                            0.75
                        } else {
                            0.96
                        };
                        self.lambda[b] = (a * self.lambda[b] + (1.0 - a) * inst_lam)
                            .clamp(LAMBDA_MIN, LAMBDA_MAX);
                    }
                    if b_x[b] > X_ACTIVE_THRESH {
                        let inst_cx = (b_e[b] / b_x[b]).clamp(cx_lo, cx_hi);
                        let a = if inst_cx < self.c_x[b] {
                            0.75
                        } else if cold_start {
                            0.70
                        } else {
                            0.97
                        };
                        self.c_x[b] = (a * self.c_x[b] + (1.0 - a) * inst_cx).clamp(cx_lo, cx_hi);
                    }
                    if !cold_start
                        && total_y > Y_ACTIVE_THRESH
                        && r_harm_unit[b] > 2.0 * self.n_floor[b]
                    {
                        // Adapt per-band nonlinear scale so a distortion spur or DC offset in one
                        // band never inflates suppression across clean speech formant bands.
                        let excess = (b_e[b] - r_lin_arr[b]).max(0.0);
                        let inst_nl = (excess / r_harm_unit[b]).clamp(NL_GAIN_MIN, NL_GAIN_MAX);
                        let a = if inst_nl < self.nl_gain[b] {
                            0.85
                        } else {
                            0.80
                        };
                        self.nl_gain[b] = (a * self.nl_gain[b] + (1.0 - a) * inst_nl)
                            .clamp(NL_GAIN_MIN, NL_GAIN_MAX);
                    }
                }
                // Quiet-band noise floor tracking (only when echo prediction is quiet too).
                if !play_any && r_echo[b] < self.n_floor[b] {
                    self.update_band_noise_floor(b, b_e[b]);
                }
            }
        }

        // 8. Decision-directed Wiener gain with fast first-frame attack + 3-tap cross-band smoothing.
        let degraded_now = play_any && !echo_healthy;
        let degraded_seam = degraded_now || self.prev_degraded;
        let mut g_raw = [1.0f32; NUM_BANDS];
        let mut g_raw_kws = [1.0f32; NUM_BANDS];
        if degraded_seam {
            // S2S fails closed in spectrum as defense in depth alongside `echo_gated = Some(true)`.
            // KWS keeps unity passthrough when reference is untrusted so the user can still
            // interrupt playback with a wake/retreat word (echo guard handles self-heard veto).
            g_raw.fill(G_MIN);
            g_raw_kws.fill(1.0);
        } else {
            for b in 0..NUM_BANDS {
                let noise_plus_echo = OVER_SUB * r_echo[b] + self.n_floor[b] + EPS;
                let gamma = (b_e[b] / noise_plus_echo).min(1e6);
                let prev_denom = OVER_SUB * self.r_echo_prev[b] + self.n_floor[b] + EPS;
                let prev_snr =
                    (self.g_prev[b] * self.g_prev[b] * self.b_e_prev[b] / prev_denom).min(1e6);
                let xi = ALPHA_DD * prev_snr + (1.0 - ALPHA_DD) * (gamma - 1.0).max(0.0);
                let g_w = xi / (1.0 + xi);
                g_raw[b] = g_w.clamp(G_MIN, 1.0);
                g_raw_kws[b] = g_w.clamp(G_MIN_KWS, 1.0);
            }
        }
        self.prev_degraded = degraded_now;

        let smooth_and_ramp =
            |raw: &[f32; NUM_BANDS], floor: f32, tail_left: u8| -> [f32; NUM_BANDS] {
                let mut out = [1.0f32; NUM_BANDS];
                for b in 0..NUM_BANDS {
                    let left = if b == 0 { raw[0] } else { raw[b - 1] };
                    let right = if b + 1 == NUM_BANDS {
                        raw[NUM_BANDS - 1]
                    } else {
                        raw[b + 1]
                    };
                    out[b] = (0.2 * left + 0.6 * raw[b] + 0.2 * right).clamp(floor, 1.0);
                }
                if !play_any && tail_left <= RAMP_FRAMES {
                    let blend = ((RAMP_FRAMES + 1 - tail_left) as f32 / (RAMP_FRAMES as f32))
                        .clamp(0.0, 1.0);
                    for g in &mut out {
                        *g = *g + blend * (1.0 - *g);
                    }
                }
                out
            };

        let g_smooth = smooth_and_ramp(&g_raw, G_MIN, self.tail_frames_left);
        let g_smooth_kws = smooth_and_ramp(&g_raw_kws, G_MIN_KWS, self.tail_frames_left);

        // Save decision-directed memory for next frame (never seed `b_e_prev` from
        // untrusted degraded frames so recovery never spikes `prev_snr`).
        self.g_prev = g_smooth;
        if degraded_seam {
            self.b_e_prev.fill(0.0);
            self.b_x_prev.fill(0.0);
            self.r_echo_prev = self.e_tail;
        } else {
            self.b_e_prev = b_e;
            self.b_x_prev = b_x;
            self.r_echo_prev = r_echo;
        }

        // 9–10. Apply per-band spectral gains + comfort noise + inverse FFT + 50% OLA.
        // Forward FFTs (`spec_e`, `spec_y`, `spec_x`) are computed ONCE above; only the
        // gain application + inverse FFT branches per requested output stream.
        let cni_scale = self.comfort_noise_scale();
        let add_cni = play_any || self.tail_frames_left > RAMP_FRAMES;
        let mut frame_ffts: u32 = 3; // 3 forward FFTs already executed
        let mut reported_gain_sum = 0.0f32;
        let mut reported_floor = G_MIN;
        // Snapshot frame N-1's KWS OLA tail BEFORE the KWS branch overwrites
        // `self.ola_tail_kws` with frame N's right half, so a mid-playback
        // half -> full duplex switch seeds `self.ola_tail` from frame N-1.
        let prev_ola_tail_kws = self.ola_tail_kws;

        if let Some(kws) = kws_out {
            if !self.kws_ola_primed {
                self.ola_tail_kws = self.ola_tail;
                self.kws_ola_primed = true;
            }
            // Preserve unmodified `spec_e` when S2S synthesis also needs it.
            let spec_target = if s2s_out.is_some() {
                self.spec_kws = self.spec_e;
                &mut self.spec_kws
            } else {
                &mut self.spec_e
            };
            let mut gain_sum = 0.0f32;
            for b in 0..NUM_BANDS {
                let g = g_smooth_kws[b];
                gain_sum += g;
                let lo = BAND_EDGES[b];
                let hi = BAND_EDGES[b + 1];
                for k in lo..hi {
                    scale_bin(spec_target, k, g);
                }
                if g < 0.5 && add_cni {
                    let cni_band_power = (1.0 - g * g).max(0.0) * (self.n_floor[b] * cni_scale);
                    if cni_band_power > 0.0 {
                        let amp =
                            (cni_band_power / (2.0 * self.band_weight_sum[b])).sqrt() * SQRT_3;
                        for k in lo..hi {
                            if k == 0 || k == FFT_SIZE / 2 {
                                continue;
                            }
                            let n_re = next_uniform_bipolar(&mut self.prng_state) * amp;
                            let n_im = next_uniform_bipolar(&mut self.prng_state) * amp;
                            spec_target[2 * k - 1] += n_re;
                            spec_target[2 * k] += n_im;
                        }
                    }
                }
            }
            self.fft.inverse(spec_target, &mut self.time_out);
            for k in 0..FRAME {
                let out_sample = self.ola_tail_kws[k] + self.window[k] * self.time_out[k];
                kws[k] = f32_to_i16(out_sample);
                self.ola_tail_kws[k] = self.window[FRAME + k] * self.time_out[FRAME + k];
            }
            frame_ffts += 1;
            reported_gain_sum = gain_sum;
            reported_floor = G_MIN_KWS;
        } else {
            self.kws_ola_primed = false;
        }

        if let Some(s2s) = s2s_out {
            if !self.s2s_ola_primed {
                self.ola_tail = prev_ola_tail_kws;
                self.s2s_ola_primed = true;
            }
            let mut gain_sum = 0.0f32;
            for b in 0..NUM_BANDS {
                let g = g_smooth[b];
                gain_sum += g;
                let lo = BAND_EDGES[b];
                let hi = BAND_EDGES[b + 1];
                for k in lo..hi {
                    scale_bin(&mut self.spec_e, k, g);
                }
                if g < 0.5 && add_cni {
                    let cni_band_power = (1.0 - g * g).max(0.0) * (self.n_floor[b] * cni_scale);
                    if cni_band_power > 0.0 {
                        let amp =
                            (cni_band_power / (2.0 * self.band_weight_sum[b])).sqrt() * SQRT_3;
                        for k in lo..hi {
                            if k == 0 || k == FFT_SIZE / 2 {
                                continue;
                            }
                            let n_re = next_uniform_bipolar(&mut self.prng_state) * amp;
                            let n_im = next_uniform_bipolar(&mut self.prng_state) * amp;
                            self.spec_e[2 * k - 1] += n_re;
                            self.spec_e[2 * k] += n_im;
                        }
                    }
                }
            }
            self.fft.inverse(&self.spec_e, &mut self.time_out);
            for k in 0..FRAME {
                let out_sample = self.ola_tail[k] + self.window[k] * self.time_out[k];
                s2s[k] = f32_to_i16(out_sample);
                self.ola_tail[k] = self.window[FRAME + k] * self.time_out[FRAME + k];
            }
            frame_ffts += 1;
            reported_gain_sum = gain_sum;
            reported_floor = G_MIN;
        } else {
            self.s2s_ola_primed = false;
        }

        self.prev_e = e_in;
        self.prev_y = y_in;
        self.prev_x = x_in;
        self.total_fft_calls += frame_ffts as u64;

        let avg_g = (reported_gain_sum / NUM_BANDS as f32).max(reported_floor);
        let avg_gain_db = 20.0 * avg_g.log10();
        (true, avg_gain_db, frame_ffts)
    }

    fn update_idle_noise_estimate(&mut self) {
        let mut sq = 0.0f32;
        for &s in &self.prev_e {
            sq += s * s;
        }
        let frame_var = (sq / FRAME as f32).clamp(NOISE_FLOOR_MIN_VAR, NOISE_FLOOR_MAX_VAR);
        if !self.idle_noise_init {
            self.idle_noise_var = frame_var;
            self.idle_noise_init = true;
        } else if frame_var < self.idle_noise_var {
            self.idle_noise_var = 0.85 * self.idle_noise_var + 0.15 * frame_var;
        } else if frame_var < 3.0 * self.idle_noise_var {
            self.idle_noise_var = 0.99 * self.idle_noise_var + 0.01 * frame_var;
        }
    }

    fn seed_band_noise_floor(&mut self, time_var: f32) {
        // Windowed analysis power equals `0.5 * time_var` distributed across Parseval weights.
        let total_win_power = 0.5 * time_var.clamp(NOISE_FLOOR_MIN_VAR, NOISE_FLOOR_MAX_VAR);
        for b in 0..NUM_BANDS {
            self.n_floor[b] = total_win_power * (self.band_weight_sum[b] / self.total_bin_weight);
        }
        self.n_floor_init = true;
    }

    fn update_band_noise_floor(&mut self, b: usize, band_power: f32) {
        let min_b = 0.5 * NOISE_FLOOR_MIN_VAR * (self.band_weight_sum[b] / self.total_bin_weight);
        let max_b = 0.5 * NOISE_FLOOR_MAX_VAR * (self.band_weight_sum[b] / self.total_bin_weight);
        let p = band_power.clamp(min_b, max_b);
        if p < self.n_floor[b] {
            self.n_floor[b] = 0.85 * self.n_floor[b] + 0.15 * p;
        } else if p < 2.0 * self.n_floor[b] {
            self.n_floor[b] = 0.995 * self.n_floor[b] + 0.005 * p;
        }
    }

    /// Scale factor mapping `n_floor[b]` to comfort-noise band power so total CNI RMS
    /// stays matched to the room floor while strictly capped inside `[-90 dBFS, -75 dBFS]`.
    fn comfort_noise_scale(&self) -> f32 {
        let total_n: f32 = self.n_floor.iter().sum();
        if total_n <= EPS {
            return 0.0;
        }
        // `n_floor` stores windowed power (`0.5 * time_var`), so `2.0 * total_n` is room variance.
        let target_var = (2.0 * total_n).clamp(CNI_MIN_POWER, CNI_MAX_POWER);
        target_var / total_n
    }
}

#[inline]
fn next_uniform_bipolar(prng_state: &mut u32) -> f32 {
    let mut x = *prng_state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *prng_state = x;
    (x as f32) * (2.0 / (u32::MAX as f32)) - 1.0
}

#[inline]
fn bin_weight(k: usize) -> f32 {
    if k == 0 || k == FFT_SIZE / 2 {
        1.0
    } else {
        2.0
    }
}

#[inline]
fn bin_power(spec: &[f32; FFT_SIZE], k: usize) -> f32 {
    if k == 0 {
        let r = spec[0];
        r * r
    } else if k == FFT_SIZE / 2 {
        let r = spec[FFT_SIZE - 1];
        r * r
    } else {
        let re = spec[2 * k - 1];
        let im = spec[2 * k];
        re * re + im * im
    }
}

#[inline]
fn scale_bin(spec: &mut [f32; FFT_SIZE], k: usize, gain: f32) {
    if k == 0 {
        spec[0] *= gain;
    } else if k == FFT_SIZE / 2 {
        spec[FFT_SIZE - 1] *= gain;
    } else {
        spec[2 * k - 1] *= gain;
        spec[2 * k] *= gain;
    }
}

#[inline]
fn f32_to_i16(v: f32) -> i16 {
    (v * SCALE_I16).round().clamp(-32768.0, 32767.0) as i16
}

fn power_to_dbfs(mean_sq: f64) -> f32 {
    if mean_sq <= 1e-12 {
        -120.0
    } else {
        (10.0 * mean_sq.log10()) as f32
    }
}

#[cfg(test)]
#[path = "res_tests.rs"]
mod tests;
