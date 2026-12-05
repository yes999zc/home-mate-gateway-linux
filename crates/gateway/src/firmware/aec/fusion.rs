//! Seven-mic / six-mic ring fusion: ported from the rui array1 candidate
//! (0002-rui-seven-mic-array.patch, device/internal/beamformer/array_mix.go).
//!
//! A circular array with unknown source azimuth can combine low frequencies
//! coherently; at higher frequencies the same average cancels speech
//! arriving across the ring, so a complementary crossover keeps a single
//! un-comb-filtered mic up there:
//! - `FusionMode::CentreMic` (Echo Dot 2): low band (`< 1.4 kHz`) = 7-mic array
//!   average, high band (`> 1.4 kHz`) = physical top-centre mic (`ch6`).
//!   Weights and the 1 ms delay are FIXED.
//! - `FusionMode::RingOnly` (LX06, 6 perimeter mics, no physical centre mic):
//!   low band (`< 1.4 kHz`) = 6-mic coherent perimeter average (`mean(ch0..5)`),
//!   high band (`> 1.4 kHz`) = post-AEC dynamically selected strongest perimeter
//!   mic among `ch0..5` based on smoothed high-band energy with `+2.5 dB`
//!   hysteresis, `240 ms` dwell guard, and `10 ms` raised-cosine crossfade.
//!   Because selection runs AFTER the 6 independent SpeexDSP MDF cancellers,
//!   linear AEC convergence is completely unaffected while eliminating the 180°
//!   acoustic shadow behind a fixed perimeter mic (Issue #95).
//!
//! Upstream EchoMuse's "beamformer" module is NOT this — it picks one mic
//! (centre or wake-selected). Don't confuse them (user direction 2026-11-08).

const TAPS: usize = 33;
const DELAY: usize = TAPS / 2; // 16 samples = 1ms @16k
const CROSSOVER_HZ: f64 = 1400.0;
const SAMPLE_RATE: f64 = 16000.0;
const NUM_MICS: usize = 7;
pub const PERIMETER_MICS: usize = 6;

/// Hop size (20 ms @ 16 kHz, matching `aec::FRAME`) for high-band energy
/// evaluation in `RingOnly` mode.
const ENERGY_HOP: usize = 320;
/// 1st-order high-pass IIR coefficient for 1400 Hz @ 16 kHz:
/// `alpha = 1 / (1 + 2*pi*fc/fs)`.
const HPF_ALPHA: f64 = 0.645_251_8;
/// Exponential moving average decay per 20 ms hop (`tau ≈ 29 ms`).
const EMA_DECAY: f64 = 0.5;
/// `+2.5 dB` energy hysteresis ratio (`10^(2.5 / 10)`) required for a
/// challenger mic to displace the currently selected high-band mic.
const HYSTERESIS_RATIO: f64 = 1.778_279_4;
/// Minimum dwell holdoff after a mic switch: 12 × 20 ms = 240 ms.
const DWELL_HOPS: u32 = 12;
/// Consecutive 20 ms hops a challenger must win before switching (40 ms),
/// rejecting isolated single-frame impulses while switching well inside the
/// opening syllable of a wake word.
const CONFIRM_HOPS: u32 = 2;
/// Raised-cosine crossfade duration on mic switch: 160 samples = 10 ms @ 16 kHz.
const CROSSFADE_SAMPLES: usize = 160;
/// Minimum high-band mean-square energy (`RMS >= 30`, ~`-60.8 dBFS`) required
/// to trigger a mic switch, safely above LX06's `-65 dBFS` noise floor while
/// tracking quiet far-field `-55 dBFS` speech.
const MIN_SWITCH_ENERGY: f64 = 900.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FusionMode {
    CentreMic,
    RingOnly,
}

struct RingSelector {
    active_mic: usize,
    prev_mic: usize,
    fade_pos: usize,
    external_mic: Option<usize>,
    hpf_prev_x: [f64; PERIMETER_MICS],
    hpf_prev_y: [f64; PERIMETER_MICS],
    hop_energy: [f64; PERIMETER_MICS],
    hop_samples: usize,
    ema_energy: [f64; PERIMETER_MICS],
    dwell_hops: u32,
    candidate_mic: Option<usize>,
    candidate_streak: u32,
}

impl RingSelector {
    fn new() -> Self {
        Self {
            active_mic: 0,
            prev_mic: 0,
            fade_pos: CROSSFADE_SAMPLES,
            external_mic: None,
            hpf_prev_x: [0.0; PERIMETER_MICS],
            hpf_prev_y: [0.0; PERIMETER_MICS],
            hop_energy: [0.0; PERIMETER_MICS],
            hop_samples: 0,
            ema_energy: [0.0; PERIMETER_MICS],
            dwell_hops: 0,
            candidate_mic: None,
            candidate_streak: 0,
        }
    }

    fn start_switch(&mut self, target: usize) {
        let target = target.min(PERIMETER_MICS - 1);
        if target == self.active_mic {
            return;
        }
        self.prev_mic = self.active_mic;
        self.active_mic = target;
        self.fade_pos = 0;
        self.dwell_hops = DWELL_HOPS;
        self.candidate_mic = None;
        self.candidate_streak = 0;
    }

    fn set_external_mic(&mut self, target: usize) {
        let target = target.min(PERIMETER_MICS - 1);
        self.external_mic = Some(target);
        if target != self.active_mic {
            self.prev_mic = self.active_mic;
            self.active_mic = target;
            self.fade_pos = 0;
        }
    }

    #[inline]
    fn observe_sample(&mut self, chans: &[&[i16]], i: usize) {
        if self.external_mic.is_some() {
            return;
        }
        for (c, ch) in chans.iter().take(PERIMETER_MICS).enumerate() {
            let x = ch[i] as f64;
            let y = HPF_ALPHA * (self.hpf_prev_y[c] + x - self.hpf_prev_x[c]);
            self.hpf_prev_x[c] = x;
            self.hpf_prev_y[c] = y;
            self.hop_energy[c] += y * y;
        }
        self.hop_samples += 1;
        if self.hop_samples == ENERGY_HOP {
            self.evaluate_hop();
        }
    }

    fn evaluate_hop(&mut self) {
        let inv_n = 1.0 / ENERGY_HOP as f64;
        let mut hop_mean_sq = [0.0f64; PERIMETER_MICS];
        for (c, mean_slot) in hop_mean_sq.iter_mut().enumerate() {
            let mean_sq = self.hop_energy[c] * inv_n;
            *mean_slot = mean_sq;
            self.ema_energy[c] = EMA_DECAY * self.ema_energy[c] + (1.0 - EMA_DECAY) * mean_sq;
            self.hop_energy[c] = 0.0;
        }
        self.hop_samples = 0;

        if self.dwell_hops > 0 {
            self.dwell_hops -= 1;
        }

        let mut best_mic = self.active_mic;
        let mut best_energy = self.ema_energy[self.active_mic];
        for (c, &e) in self.ema_energy.iter().enumerate() {
            if e > best_energy {
                best_energy = e;
                best_mic = c;
            }
        }

        let cur_energy = self.ema_energy[self.active_mic];
        // Require the challenger to be actively sustained on BOTH the smoothed
        // EMA (hysteresis margin) AND the current 20 ms hop (at least 25% of
        // its own EMA, rejecting both silence and brief HPF ring-down tails
        // after an isolated single-frame impulse).
        if best_mic != self.active_mic
            && best_energy >= MIN_SWITCH_ENERGY
            && best_energy > cur_energy * HYSTERESIS_RATIO
            && hop_mean_sq[best_mic] >= MIN_SWITCH_ENERGY
            && hop_mean_sq[best_mic] >= 0.25 * best_energy
            && hop_mean_sq[best_mic] > hop_mean_sq[self.active_mic]
        {
            if self.candidate_mic == Some(best_mic) {
                self.candidate_streak = self.candidate_streak.saturating_add(1);
            } else {
                self.candidate_mic = Some(best_mic);
                self.candidate_streak = 1;
            }
            if self.dwell_hops == 0 && self.candidate_streak >= CONFIRM_HOPS {
                self.start_switch(best_mic);
            }
        } else {
            self.candidate_mic = None;
            self.candidate_streak = 0;
        }
    }

    #[inline]
    fn high_sample(&mut self, chans: &[&[i16]], i: usize) -> f64 {
        if self.fade_pos < CROSSFADE_SAMPLES {
            let p = (self.fade_pos + 1) as f64 / CROSSFADE_SAMPLES as f64;
            let w = 0.5 * (1.0 - (std::f64::consts::PI * p).cos());
            self.fade_pos += 1;
            (1.0 - w) * (chans[self.prev_mic][i] as f64) + w * (chans[self.active_mic][i] as f64)
        } else {
            chans[self.active_mic][i] as f64
        }
    }
}

/// Windowed-sinc (Hamming) lowpass at the crossover, normalized to unit DC
/// gain — computed once.
fn lowpass_taps() -> [f64; TAPS] {
    let mut taps = [0f64; TAPS];
    let cutoff = 2.0 * CROSSOVER_HZ / SAMPLE_RATE;
    let mut sum = 0f64;
    for (i, tap) in taps.iter_mut().enumerate().take(TAPS) {
        let x = std::f64::consts::PI * (i as f64 - DELAY as f64);
        let ideal = if x == 0.0 {
            cutoff
        } else {
            (cutoff * x).sin() / x
        };
        *tap = ideal
            * (0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (TAPS - 1) as f64).cos());
        sum += *tap;
    }
    for t in taps.iter_mut() {
        *t /= sum;
    }
    taps
}

pub struct ArrayMixer {
    mode: FusionMode,
    ring: RingSelector,
    lowpass: [f64; TAPS],
    centre: [f64; TAPS],
    difference: [f64; TAPS],
    next: usize,
    pub clipped: u64,
}

impl ArrayMixer {
    pub fn new() -> ArrayMixer {
        Self::with_mode(FusionMode::CentreMic)
    }

    /// Construct a 6-mic ring-only mixer (LX06) with 360° omnidirectional
    /// high-band mic selection (`ch0..5`, no physical centre mic `ch6`).
    pub fn new_ring_only() -> ArrayMixer {
        Self::with_mode(FusionMode::RingOnly)
    }

    fn with_mode(mode: FusionMode) -> ArrayMixer {
        ArrayMixer {
            mode,
            ring: RingSelector::new(),
            lowpass: lowpass_taps(),
            centre: [0.0; TAPS],
            difference: [0.0; TAPS],
            next: 0,
            clipped: 0,
        }
    }

    pub fn is_ring_only(&self) -> bool {
        self.mode == FusionMode::RingOnly
    }

    /// Index of the microphone currently supplying the high-band (`> 1.4 kHz`)
    /// channel: `6` for `CentreMic` (Dot2), or `0..6` for `RingOnly` (LX06).
    pub fn selected_high_mic(&self) -> usize {
        match self.mode {
            FusionMode::CentreMic => centre::CENTRE,
            FusionMode::RingOnly => self.ring.active_mic,
        }
    }

    /// Lock `RingOnly` high-band selection to follow an externally chosen mic
    /// index (e.g. syncing pre-AEC `guard_mix`/`pre_aec` to post-AEC
    /// `pipeline.fuse` with the same smooth crossfade). No-op in `CentreMic`
    /// mode.
    pub fn set_external_high_mic(&mut self, mic: usize) {
        if self.mode == FusionMode::RingOnly {
            self.ring.set_external_mic(mic);
        }
    }

    #[inline]
    fn crossover_tick(&mut self, low_avg: f64, high: f64) -> i16 {
        self.centre[self.next] = high;
        self.difference[self.next] = low_avg - high;
        let mut middle = self.next as isize - DELAY as isize;
        if middle < 0 {
            middle += TAPS as isize;
        }
        let mut mixed = self.centre[middle as usize];
        let mut j = self.next as isize;
        for tap in self.lowpass.iter() {
            mixed += tap * self.difference[j as usize];
            j -= 1;
            if j < 0 {
                j = TAPS as isize - 1;
            }
        }
        self.next = (self.next + 1) % TAPS;
        // All paths are already in the i16 domain (the established
        // `>>4` S24 decode scale) — clamp directly, no renormalization
        // (the Go original works in [-1,1) floats and quantizes at the
        // end; same arithmetic, one fewer scale hop).
        let sample = mixed.round();
        if sample > 32767.0 {
            self.clipped += 1;
            32767
        } else if sample < -32768.0 {
            self.clipped += 1;
            -32768
        } else {
            sample as i16
        }
    }

    /// Fuse equal-length channels (post-AEC cleaned mics) into `out`.
    /// - `CentreMic` (Dot2): requires 7 channels (`ch0..5` perimeter + `ch6`
    ///   physical centre).
    /// - `RingOnly` (LX06): requires at least 6 channels and fuses `ch0..5`
    ///   only (ignoring any `ch6` pad).
    pub fn process(&mut self, chans: &[&[i16]], out: &mut [i16]) {
        match self.mode {
            FusionMode::CentreMic => {
                assert_eq!(chans.len(), NUM_MICS, "seven mic channels");
                assert_eq!(chans[0].len(), out.len(), "block length");
                let centre_ch = &chans[centre::CENTRE];
                for (i, dst) in out.iter_mut().enumerate() {
                    let mut sum = 0f64;
                    for ch in chans {
                        sum += ch[i] as f64;
                    }
                    let centre = centre_ch[i] as f64;
                    *dst = self.crossover_tick(sum / NUM_MICS as f64, centre);
                }
            }
            FusionMode::RingOnly => {
                assert!(
                    chans.len() >= PERIMETER_MICS,
                    "at least six perimeter mic channels"
                );
                for ch in chans.iter().take(PERIMETER_MICS) {
                    assert_eq!(ch.len(), out.len(), "block length");
                }
                for (i, dst) in out.iter_mut().enumerate() {
                    self.ring.observe_sample(chans, i);
                    let mut sum = 0f64;
                    for ch in chans.iter().take(PERIMETER_MICS) {
                        sum += ch[i] as f64;
                    }
                    let high = self.ring.high_sample(chans, i);
                    *dst = self.crossover_tick(sum / PERIMETER_MICS as f64, high);
                }
            }
        }
    }
}

// Channel index of the centre mic within the fusion input.
mod centre {
    pub const CENTRE: usize = 6;
}

impl Default for ArrayMixer {
    fn default() -> Self {
        ArrayMixer::new()
    }
}

/// Shared inputs for the mixer regression and its offline generator.
#[cfg(test)]
#[path = "fusion_golden_scenarios.rs"]
mod golden_scenarios;
/// PR #96: the Dot2 path is sample-identical to `main` (layers A, B and C).
#[cfg(test)]
#[path = "fusion_golden_tests.rs"]
mod golden_tests;
/// The `main` mixer that the Dot2 path must not change (test-only, verbatim).
#[cfg(test)]
#[path = "fusion_reference_main.rs"]
mod reference_main;
/// PR #96 bench 8.3.1: the ring cross-fade dip between delayed mics.
#[cfg(test)]
#[path = "fusion_ring_phase_tests.rs"]
mod ring_phase_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(xs: &[i16]) -> f64 {
        let sq: f64 = xs.iter().map(|&v| (v as f64) * (v as f64)).sum();
        (sq / xs.len().max(1) as f64).sqrt()
    }

    fn sine_wave(len: usize, freq_hz: f64, amp: f64, phase_rad: f64) -> Vec<i16> {
        (0..len)
            .map(|i| {
                let t = i as f64 / SAMPLE_RATE;
                (2.0 * std::f64::consts::PI * freq_hz * t + phase_rad)
                    .sin()
                    .mul_add(amp, 0.0)
                    .round() as i16
            })
            .collect()
    }

    /// DC through the fusion must return the array average: all channels
    /// equal constant → output equals that constant (unity DC gain).
    #[test]
    fn dc_gain_is_array_average() {
        let mut m = ArrayMixer::new();
        const N: usize = 512;
        let chans: Vec<Vec<i16>> = (0..NUM_MICS).map(|_| vec![1000i16; N]).collect();
        let refs: Vec<&[i16]> = chans.iter().map(|c| c.as_slice()).collect();
        let mut out = vec![0i16; N];
        m.process(&refs, &mut out);
        // After the 33-tap warmup the output settles on the average.
        let tail_avg: f64 = out[N - 64..].iter().map(|&s| s as f64).sum::<f64>() / 64.0;
        assert!((tail_avg - 1000.0).abs() < 2.0, "tail average {tail_avg}");
        assert_eq!(m.clipped, 0);
    }

    /// High band belongs to the centre mic on Dot2: with the six perimeter mics
    /// silent and the centre carrying a signal above the crossover, the
    /// output follows the centre after the 1ms alignment delay.
    #[test]
    fn high_band_follows_centre() {
        let mut m = ArrayMixer::new();
        assert!(!m.is_ring_only());
        assert_eq!(m.selected_high_mic(), centre::CENTRE);
        const N: usize = 4096;
        let mut centre = vec![0i16; N];
        // 4kHz square-ish alternation, well above the 1.4kHz crossover.
        for (i, s) in centre.iter_mut().enumerate() {
            *s = if (i / 8) % 2 == 0 { 8000 } else { -8000 };
        }
        let mut chans: Vec<Vec<i16>> = (0..NUM_MICS).map(|_| vec![0i16; N]).collect();
        chans[centre::CENTRE] = centre.clone();
        let refs: Vec<&[i16]> = chans.iter().map(|c| c.as_slice()).collect();
        let mut out = vec![0i16; N];
        m.process(&refs, &mut out);
        // After warmup+delay, output ≈ centre at the same amplitude (the
        // LP path contributes ~0 at 4kHz).
        let centre_avg: f64 = centre[N - 512..].iter().map(|&s| s as f64).sum::<f64>() / 512.0;
        let out_avg: f64 = out[N - 512..].iter().map(|&s| s as f64).sum::<f64>() / 512.0;
        assert!(
            (centre_avg - out_avg).abs() < 100.0,
            "centre {centre_avg} vs out {out_avg}"
        );
        // Dot2 ignores perimeter high-band dominance when ch6 is silent.
        let mut m2 = ArrayMixer::new();
        let mut chans2: Vec<Vec<i16>> = (0..NUM_MICS).map(|_| vec![0i16; N]).collect();
        chans2[3] = sine_wave(N, 3500.0, 8000.0, 0.0);
        let refs2: Vec<&[i16]> = chans2.iter().map(|c| c.as_slice()).collect();
        let mut out2 = vec![0i16; N];
        m2.process(&refs2, &mut out2);
        assert_eq!(m2.selected_high_mic(), centre::CENTRE);
        assert!(
            rms(&out2[256..]) < 100.0,
            "Dot2 CentreMic path must stay locked to physical ch6 (got rms {:.1})",
            rms(&out2[256..])
        );
    }

    /// Issue #95: in RingOnly mode (LX06), off-axis 3.5 kHz speech arriving at
    /// ANY of the 6 perimeter mics (0°/60°/120°/180°/240°/300°, including 180°
    /// opposite ch0 with -12 dB cylindrical head-shadowing on ch0) must pass
    /// through with >0.85 gain and zero comb-filtering.
    #[test]
    fn ring_only_360_high_band_eliminates_acoustic_shadow_at_all_six_azimuths() {
        const N: usize = 3200; // 200 ms (10 hops)
        for target_mic in 0..PERIMETER_MICS {
            let mut m = ArrayMixer::new_ring_only();
            assert!(m.is_ring_only());
            let mut chans: Vec<Vec<i16>> = Vec::with_capacity(PERIMETER_MICS);
            for c in 0..PERIMETER_MICS {
                // Circular angular distance on the 6-mic ring (0..=3 steps of 60°).
                let diff = c.abs_diff(target_mic);
                let steps = diff.min(PERIMETER_MICS - diff);
                let atten = match steps {
                    0 => 1.0,  // facing speaker (0 dB)
                    1 => 0.70, // ±60° (-3 dB)
                    2 => 0.40, // ±120° (-8 dB)
                    _ => 0.25, // 180° cylindrical acoustic shadow (-12 dB)
                };
                // 60° phase step per mic (exact comb-filter null if averaged).
                let phase = (c as f64) * std::f64::consts::PI / 3.0;
                chans.push(sine_wave(N, 3500.0, 8000.0 * atten, phase));
            }
            let refs: Vec<&[i16]> = chans.iter().map(|c| c.as_slice()).collect();
            let mut out = vec![0i16; N];
            m.process(&refs, &mut out);

            assert_eq!(
                m.selected_high_mic(),
                target_mic,
                "RingOnly failed to select azimuth mic ch{target_mic}"
            );
            let target_rms = rms(&chans[target_mic][1280..]);
            let out_rms = rms(&out[1280..]);
            assert!(
                out_rms > 0.85 * target_rms,
                "azimuth ch{target_mic}: 3.5 kHz gain collapsed (target={target_rms:.1}, out={out_rms:.1}, ratio={:.3})",
                out_rms / target_rms
            );
        }
    }

    /// RingOnly low band (< 1.4 kHz) preserves exact 6-mic coherent averaging
    /// (unity gain on coherent 300 Hz signal and 1/6 scaling for single-mic low
    /// noise, ignoring ch6 even when a 7-channel slice is passed).
    #[test]
    fn ring_only_preserves_six_mic_coherent_low_band_average() {
        const N: usize = 2048;
        let lo = sine_wave(N, 300.0, 6000.0, 0.0);
        // Pass 7 channels where ch6 carries huge opposite-phase garbage to prove
        // RingOnly averages ONLY ch0..5 and completely ignores ch6.
        let mut chans: Vec<Vec<i16>> = (0..PERIMETER_MICS).map(|_| lo.clone()).collect();
        chans.push(sine_wave(N, 300.0, -18000.0, 0.0));
        let refs: Vec<&[i16]> = chans.iter().map(|c| c.as_slice()).collect();
        let mut out = vec![0i16; N];
        let mut m = ArrayMixer::new_ring_only();
        m.process(&refs, &mut out);

        let ratio = rms(&out[256..]) / rms(&lo[256..]);
        assert!(
            (ratio - 1.0).abs() < 0.05,
            "RingOnly 300 Hz coherent low-band gain drifted: ratio={ratio:.3}"
        );
    }

    /// Switching between perimeter mics is click-free (bounded sample-to-sample
    /// step during crossfade), respects +2.5 dB hysteresis, enforces the 240 ms
    /// dwell guard, and rejects sub-floor noise and single-frame spikes.
    #[test]
    fn ring_only_switching_is_click_free_and_respects_hysteresis_and_dwell() {
        let mut m = ArrayMixer::new_ring_only();

        // 1. Sub-floor noise (-66 dBFS on ch3 vs silence on ch0) must NOT switch.
        let mut quiet = vec![vec![0i16; ENERGY_HOP * 4]; PERIMETER_MICS];
        quiet[3] = sine_wave(ENERGY_HOP * 4, 3500.0, 20.0, 0.0);
        let refs: Vec<&[i16]> = quiet.iter().map(|c| c.as_slice()).collect();
        let mut out = vec![0i16; ENERGY_HOP * 4];
        m.process(&refs, &mut out);
        assert_eq!(m.selected_high_mic(), 0, "sub-floor noise must not switch");

        // 2. Single 20 ms spike on ch3 followed by quiet must NOT switch (CONFIRM_HOPS = 2).
        let mut spike = vec![vec![0i16; ENERGY_HOP]; PERIMETER_MICS];
        spike[3] = sine_wave(ENERGY_HOP, 3500.0, 8000.0, 0.0);
        let refs: Vec<&[i16]> = spike.iter().map(|c| c.as_slice()).collect();
        let mut out_hop = vec![0i16; ENERGY_HOP];
        m.process(&refs, &mut out_hop);
        assert_eq!(
            m.selected_high_mic(),
            0,
            "single 20 ms spike must not switch"
        );

        let zeros = vec![vec![0i16; ENERGY_HOP * 6]; PERIMETER_MICS];
        let zrefs: Vec<&[i16]> = zeros.iter().map(|c| c.as_slice()).collect();
        let mut zout = vec![0i16; ENERGY_HOP * 6];
        m.process(&zrefs, &mut zout);
        assert_eq!(m.selected_high_mic(), 0);

        // 3. Hysteresis: ch1 only +1.5 dB (1.1885x amp) louder than ch0 must NOT switch.
        let mut hyst = vec![vec![0i16; ENERGY_HOP * 8]; PERIMETER_MICS];
        hyst[0] = sine_wave(ENERGY_HOP * 8, 3500.0, 5000.0, 0.0);
        hyst[1] = sine_wave(ENERGY_HOP * 8, 3500.0, 5000.0 * 1.1885, 0.0);
        let hrefs: Vec<&[i16]> = hyst.iter().map(|c| c.as_slice()).collect();
        let mut hout = vec![0i16; ENERGY_HOP * 8];
        m.process(&hrefs, &mut hout);
        assert_eq!(
            m.selected_high_mic(),
            0,
            "+1.5 dB challenger must stay inside +2.5 dB hysteresis band"
        );

        // 4. Genuine switch ch0 -> ch3 (opposite-phase 2 kHz waves, +12 dB on ch3):
        //    must switch cleanly with bounded sample-to-sample step (no click/pop).
        let mut m_sw = ArrayMixer::new_ring_only();
        const SEG: usize = ENERGY_HOP * 4; // 80 ms
        let mut a = vec![vec![0i16; SEG]; PERIMETER_MICS];
        // Establish steady 2 kHz signal on ch0, then switch dominance to opposite-phase ch3.
        a[0] = sine_wave(SEG, 2000.0, 6000.0, 0.0);
        let arefs: Vec<&[i16]> = a.iter().map(|c| c.as_slice()).collect();
        let mut aout = vec![0i16; SEG];
        m_sw.process(&arefs, &mut aout);
        assert_eq!(m_sw.selected_high_mic(), 0);

        // Now ch3 dominates at +12 dB (amp 6000) with opposite phase (pi) while ch0 drops to 1500.
        let mut b = vec![vec![0i16; SEG]; PERIMETER_MICS];
        b[0] = sine_wave(SEG, 2000.0, 1500.0, 0.0);
        b[3] = sine_wave(SEG, 2000.0, 6000.0, std::f64::consts::PI);
        let brefs: Vec<&[i16]> = b.iter().map(|c| c.as_slice()).collect();
        let mut bout = vec![0i16; SEG];
        m_sw.process(&brefs, &mut bout);
        assert_eq!(m_sw.selected_high_mic(), 3, "must switch to +12 dB ch3");

        // Natural max step of a 6000-amp 2 kHz sine @ 16 kHz is 6000 * 2*sin(pi/8) ≈ 4592.
        // A hard switch between opposite phases could jump >9000; raised-cosine
        // crossfade keeps every sample-to-sample step close to the natural wave slope.
        let max_step = bout
            .windows(2)
            .map(|w| (w[1] as i32 - w[0] as i32).abs())
            .max()
            .unwrap_or(0);
        assert!(
            max_step < 5200,
            "click/pop detected during ch0->ch3 switch: max sample step = {max_step}"
        );

        // 5. Dwell guard: immediately after switching to ch3, ch5 dominates by +12 dB
        //    for 160 ms (8 hops < DWELL_HOPS=12 = 240 ms) -> MUST stay on ch3!
        let mut c = vec![vec![0i16; ENERGY_HOP * 8]; PERIMETER_MICS];
        c[3] = sine_wave(ENERGY_HOP * 8, 3500.0, 1500.0, 0.0);
        c[5] = sine_wave(ENERGY_HOP * 8, 3500.0, 6000.0, 0.0);
        let crefs: Vec<&[i16]> = c.iter().map(|v| v.as_slice()).collect();
        let mut cout = vec![0i16; ENERGY_HOP * 8];
        m_sw.process(&crefs, &mut cout);
        assert_eq!(
            m_sw.selected_high_mic(),
            3,
            "dwell guard must hold ch3 during first 240 ms after switch"
        );

        // After another 120 ms (total 280 ms > 240 ms dwell), switch to ch5 completes.
        let mut d = vec![vec![0i16; ENERGY_HOP * 6]; PERIMETER_MICS];
        d[3] = sine_wave(ENERGY_HOP * 6, 3500.0, 1500.0, 0.0);
        d[5] = sine_wave(ENERGY_HOP * 6, 3500.0, 6000.0, 0.0);
        let drefs: Vec<&[i16]> = d.iter().map(|v| v.as_slice()).collect();
        let mut dout = vec![0i16; ENERGY_HOP * 6];
        m_sw.process(&drefs, &mut dout);
        assert_eq!(
            m_sw.selected_high_mic(),
            5,
            "must switch to ch5 once 240 ms dwell expires"
        );
    }
}
