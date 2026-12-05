//! Device-side AEC: per-mic Speex cancellation → seven-mic fusion → single
//! mono uplink (G6, user direction 2026-11-08: AEC lives ON the device; the
//! server side stays off). Three pieces:
//!
//! - `speex`: safe FFI over the vendored SpeexDSP MDF canceller
//!   (speexdsp/, EchoMuse's floating-point build flags).
//! - `dealias`: rebuilds the ch8 hardware reference without its decimation
//!   aliases by matching it against the firmware's own playback output ring
//!   (port of EchoMuse's aec/dealias.go; without this the canceller chases
//!   spectral ghosts — 1dB vs 25.7dB cancellation, their measurement).
//! - `fusion`: the real seven-mic merge (33-tap complementary crossover at
//!   1.4kHz, 1ms centre alignment — port of the rui array1 candidate; NOT
//!   upstream's pick-one-mic "beamformer").
//!
//! Topology per the user's directive: cancel each mic ch0..6 against the
//! cleaned reference FIRST, then fuse the seven CLEANED channels. The
//! uplink scale keeps the established `>>4` S24 decode calibration.

use std::sync::Arc;

pub mod dealias;
pub mod fusion;
pub mod res;
pub mod speex;

/// Capture/uplink rate.
pub const SAMPLE_RATE: usize = 16000;

/// Rate handed to Speex for its parameter derivation
/// (`SPEEX_ECHO_SET_SAMPLING_RATE`) — NOT the capture rate.
///
/// R0 (2026-11-12): the cancellers never called this and ran Speex's 8 kHz
/// default by accident. Making it explicit and re-measuring ERLE turned the
/// accident into a measurement: same night, same stimulus/volume/placement,
/// 4 runs at 16000 → 20.6 dB median (19.9-20.7); 3 runs at 8000 → 21.3 dB
/// (21.1-21.7). Speex derives beta0 = 2*frame/rate (0.04 at 16k, 0.08 at
/// 8k), so at 16 kHz the filter adapts more slowly and converges less within
/// a 28 s utterance. The measured-better value wins; changing it requires
/// re-running the ERLE measurement (tools/erle_run.py + erle_report.py).
/// Evidence: deploy/dot2d/emos/results/r0-erle-20261112/.
pub const SPEEX_RATE: usize = 8000;

/// Fixed pipeline geometry (16kHz).
pub const MIC_CHANNELS: usize = 7; // ch0..6: six perimeter + centre at ch6
pub const CENTRE_CHANNEL: usize = 6;
pub const REF_CHANNEL: usize = 8; // playback loopback (aliased ch8)
/// AEC frame size in samples: 20ms — four frames per 80ms uplink block.
pub const FRAME: usize = 320;
/// Echo tail in samples. T8 root fix (2026-11-09): 1280 (80ms) → 2560
/// (160ms) — the 80ms reference window could not cover the room reverb
/// tail (ERLE 15.6dB, post-play self-hear). Measured with tail 2560:
/// ERLE median 22.8dB (voice) / 23.7dB (music), CPU 36.7% median
/// single-core (≤40% budget). Freezable parameter — change requires
/// re-running the ERLE measurement before VAD re-cal.
pub const TAIL: usize = 2560;

/// The full chain for one 80ms capture block: nine decoded channels in,
/// one fused mono block out. Stateful across blocks (filters + ring).
pub struct Pipeline {
    cancellers: Vec<speex::Canceller>,
    fuse: fusion::ArrayMixer,
    ref_cleaner: Arc<dealias::Dealias>,
    direct_clean_ref: bool,
    // Scratch, allocated once.
    mic_frames: Vec<Vec<i16>>, // [7][FRAME] per sub-frame, reused per sub
}

impl Pipeline {
    /// `tail` is the echo tail in samples (default [`TAIL`]; `--aec-tail`
    /// overrides for the tail→CPU measurement table — one binary, many
    /// points). Must be a positive multiple of FRAME.
    pub fn new(tail: usize) -> (Pipeline, Arc<dealias::Dealias>) {
        assert!(
            tail > 0 && tail.is_multiple_of(FRAME),
            "tail must be a positive multiple of FRAME"
        );
        let ref_cleaner = Arc::new(dealias::Dealias::new());
        (
            Pipeline {
                cancellers: (0..MIC_CHANNELS)
                    .map(|_| speex::Canceller::new(FRAME, tail, SPEEX_RATE))
                    .collect(),
                fuse: fusion::ArrayMixer::new(),
                ref_cleaner: ref_cleaner.clone(),
                direct_clean_ref: false,
                mic_frames: (0..MIC_CHANNELS).map(|_| vec![0i16; FRAME]).collect(),
            },
            ref_cleaner,
        )
    }

    /// Enable direct clean reference mode for boards (e.g. LX06) whose
    /// hardware digital loopback is already anti-alias-decimated from 48 kHz
    /// synchronously with the microphone channels.
    pub fn set_direct_clean_ref(&mut self, direct: bool) {
        self.direct_clean_ref = direct;
    }

    pub fn is_direct_clean_ref(&self) -> bool {
        self.direct_clean_ref
    }

    /// Enable 6-mic ring-only 360° high-band fusion (LX06: 6 perimeter mics
    /// `ch0..5`, no physical top-centre mic `ch6`). Runs 6 independent SpeexDSP
    /// MDF cancellers and performs dynamic post-AEC high-band selection across
    /// `ch0..5` without disturbing linear AEC convergence.
    pub fn set_ring_only_fusion(&mut self, ring_only: bool) {
        if ring_only != self.fuse.is_ring_only() {
            self.fuse = if ring_only {
                fusion::ArrayMixer::new_ring_only()
            } else {
                fusion::ArrayMixer::new()
            };
        }
    }

    pub fn is_ring_only_fusion(&self) -> bool {
        self.fuse.is_ring_only()
    }

    pub fn active_mic_channels(&self) -> usize {
        if self.fuse.is_ring_only() {
            fusion::PERIMETER_MICS
        } else {
            MIC_CHANNELS
        }
    }

    /// The mic fact for the north link, built from the same numbers as the
    /// boot log: how many cancellers report, and which fusion and dealias
    /// regime runs. The reconnect report used to say "7mic … dealias armed"
    /// on every board, which was false on the LX06 (6 cancellers, direct
    /// hardware reference) — a reported fact must be the board's own.
    pub fn report_detail(&self, tail_ms: usize, frame_ms: usize) -> String {
        let fusion_mode = if self.fuse.is_ring_only() {
            "6-mic ring-360"
        } else {
            "7-mic centre"
        };
        let dealias = if self.is_direct_clean_ref() {
            "direct-hw-ref"
        } else {
            "armed"
        };
        format!(
            "aec=on:{}mic-speex tail={tail_ms}ms frame={frame_ms}ms +fusion(33t/1.4kHz {fusion_mode}, dealias {dealias})",
            self.active_mic_channels()
        )
    }

    pub fn selected_high_mic(&self) -> usize {
        self.fuse.selected_high_mic()
    }

    pub fn dealias_stats(&self) -> dealias::Stats {
        if self.direct_clean_ref {
            dealias::Stats {
                locked: true,
                ever_locked: true,
                relocks: 0,
                losses: 0,
                backoffs: 0,
            }
        } else {
            self.ref_cleaner.stats()
        }
    }

    /// An incomplete/overrun capture block broke the microphone timeline.
    /// Keep DAC history, but require a new verified reference match.
    pub fn invalidate_capture_alignment(&self) {
        self.ref_cleaner.on_dac_drop();
    }

    /// The adaptation rate each canceller reports (one per mic channel).
    /// Diagnostics + the R0 regression test: every one must be 16000.
    pub fn sampling_rates(&self) -> Vec<i32> {
        self.cancellers.iter().map(|c| c.sampling_rate()).collect()
    }

    /// `block`: 9-channel interleaved samples for one capture read
    /// (UPLINK_FRAMES × 9, already decoded to i16 via the `>>4` scale).
    /// `out` receives the fused mono block (UPLINK_FRAMES samples).
    /// Returns the cleaned reference actually used (for diagnostics and
    /// the measure tracks) and whether EVERY 20 ms frame of the block came
    /// from a verified ring match. A block with one degraded frame must not
    /// be used for near-end decisions, even if the last frame relocked
    /// (2026-11-12: `stats().locked` sampled after the block hid exactly
    /// that loss+relock and the detector fired on a poisoned reference).
    pub fn process(&mut self, block: &[[i16; 9]], out: &mut [i16]) -> (Vec<i16>, bool) {
        let n = block.len();
        debug_assert_eq!(out.len(), n);
        let mut ref_all = Vec::with_capacity(n);
        let mut lock_all = true;
        for f in 0..n / FRAME {
            // Clean reference sub-block (never the raw aliased ch8; the
            // cleaner coasts from the output ring when its match is lost).
            let raw_ref: Vec<i16> = block[f * FRAME..(f + 1) * FRAME]
                .iter()
                .map(|s| s[REF_CHANNEL])
                .collect();
            let cleaned = if self.direct_clean_ref {
                raw_ref
            } else {
                let cleaned_ref = self.ref_cleaner.clean(&raw_ref);
                if cleaned_ref.state != dealias::LockState::Locked {
                    lock_all = false;
                }
                cleaned_ref.samples
            };
            ref_all.extend_from_slice(&cleaned);
            // Per-mic cancellation on this sub-frame.
            let active_mics = self.active_mic_channels();
            for m in 0..active_mics {
                for (i, s) in block[f * FRAME..(f + 1) * FRAME].iter().enumerate() {
                    self.mic_frames[m][i] = s[m];
                }
                self.cancellers[m].process(&mut self.mic_frames[m], &cleaned);
            }
            // Fuse the active CLEANED channels (7 mics on Dot2, 6 perimeter mics on LX06).
            let chans: Vec<&[i16]> = self.mic_frames[..active_mics]
                .iter()
                .map(|v| v.as_slice())
                .collect();
            let out_slice = &mut out[f * FRAME..(f + 1) * FRAME];
            self.fuse.process(&chans, out_slice);
        }
        (ref_all, lock_all)
    }
}

/// Runtime silent-reference watchdog for `direct_clean_ref` boards (Issue #13 RC-3).
///
/// On boards whose hardware loopback bypasses `Dealias`, a misrouted ALSA
/// loopback control (e.g., `Loopback tmdin lb source = TDMOUT_B`) delivers
/// all-zero `ch8` while the speaker plays loudly. Without this check,
/// `Pipeline::process` unconditionally reported `lock_all = true` and hid
/// broken AEC behind `EchoPathHealth::Healthy`.
#[derive(Debug, Default)]
pub struct DirectRefWatchdog {
    silent_streak: u32,
    degraded: bool,
}

impl DirectRefWatchdog {
    /// Reference below this dBFS is treated as silent/missing loopback.
    pub const SILENT_REF_DBFS: f32 = -80.0;
    /// Pre-AEC mic above this dBFS indicates active acoustic energy in the room.
    pub const LOUD_MIC_DBFS: f32 = -35.0;
    /// Sustained 80 ms playback blocks required before tripping degraded (320 ms).
    pub const TRIGGER_BLOCKS: u32 = 4;

    /// Observe one 80 ms block and return `(ref_healthy, state_changed)`.
    pub fn observe(&mut self, play_any: bool, ref_db: f32, pre_mic_db: f32) -> (bool, bool) {
        let was_degraded = self.degraded;
        if !play_any || ref_db >= Self::SILENT_REF_DBFS {
            self.silent_streak = 0;
            self.degraded = false;
        } else if pre_mic_db > Self::LOUD_MIC_DBFS {
            self.silent_streak = self.silent_streak.saturating_add(1);
            if self.silent_streak >= Self::TRIGGER_BLOCKS {
                self.degraded = true;
            }
        } else {
            // Require consecutive loud-mic blocks; isolated ambient blips during
            // silent pauses must not accumulate into a false degraded verdict.
            self.silent_streak = 0;
        }
        (!self.degraded, self.degraded != was_degraded)
    }

    pub fn is_degraded(&self) -> bool {
        self.degraded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R0 (2026-11-12): the rate is set on the whole pipeline, not just one
    /// wrapper (the loop in `Pipeline::new` is what the device runs), and the
    /// value is the measured one.
    #[test]
    fn every_canceller_gets_the_measured_rate() {
        let (pipeline, _dealias) = Pipeline::new(TAIL);
        assert_eq!(
            pipeline.sampling_rates(),
            vec![SPEEX_RATE as i32; MIC_CHANNELS]
        );
    }

    #[test]
    fn direct_ref_watchdog_degrades_only_on_sustained_silent_ref_with_loud_mic() {
        let mut wd = DirectRefWatchdog::default();
        // Quiet playback pauses (silent ref + quiet room mic) never trip degraded.
        for _ in 0..10 {
            assert_eq!(wd.observe(true, -120.0, -55.0), (true, false));
        }
        // Isolated non-consecutive ambient blips separated by quiet blocks never trip degraded.
        for _ in 0..6 {
            assert_eq!(wd.observe(true, -90.0, -20.0), (true, false));
            assert_eq!(wd.observe(true, -90.0, -55.0), (true, false));
        }
        assert!(!wd.is_degraded());
        // Loud pre-mic with silent ref trips degraded on block 4 (320 ms).
        for _ in 0..3 {
            assert_eq!(wd.observe(true, -90.0, -20.0), (true, false));
        }
        assert_eq!(wd.observe(true, -90.0, -20.0), (false, true));
        assert!(wd.is_degraded());
        assert_eq!(wd.observe(true, -120.0, -25.0), (false, false));

        // Any active reference recovers immediately.
        assert_eq!(wd.observe(true, -28.0, -22.0), (true, true));
        assert!(!wd.is_degraded());

        // Playback stop also clears degraded state.
        for _ in 0..4 {
            wd.observe(true, -120.0, -18.0);
        }
        assert!(wd.is_degraded());
        assert_eq!(wd.observe(false, -120.0, -18.0), (true, true));
    }

    /// Issue #95: ring-only Pipeline runs 6 independent SpeexDSP MDF cancellers
    /// (`ch0..5`) and selects the strongest post-AEC perimeter mic for high-band
    /// (`> 1.4 kHz`), eliminating the 180° shadow behind `ch0` while leaving
    /// Dot2's 7-mic physical centre-mic pipeline untouched.
    #[test]
    fn pipeline_ring_only_mode_recovers_180_deg_shadow_while_preserving_dot2_default() {
        let (dot2, _) = Pipeline::new(TAIL);
        assert!(!dot2.is_ring_only_fusion());
        assert_eq!(dot2.active_mic_channels(), MIC_CHANNELS);
        assert_eq!(dot2.selected_high_mic(), CENTRE_CHANNEL);

        let (mut lx06, _) = Pipeline::new(TAIL);
        lx06.set_direct_clean_ref(true);
        lx06.set_ring_only_fusion(true);
        assert!(lx06.is_ring_only_fusion());
        assert_eq!(lx06.active_mic_channels(), fusion::PERIMETER_MICS);

        // 3 blocks × 1280 samples = 240 ms of 3.5 kHz speech arriving from ch3
        // (180° opposite ch0, where ch0 is attenuated by -12 dB) with silent ref.
        const BLOCK: usize = 1280;
        let mut last_out = vec![0i16; BLOCK];
        let mut ch3_ref = Vec::with_capacity(BLOCK);
        for blk in 0..3 {
            let mut input = vec![[0i16; 9]; BLOCK];
            ch3_ref.clear();
            for (i, row) in input.iter_mut().enumerate() {
                let sample_idx = blk * BLOCK + i;
                let t = sample_idx as f64 / SAMPLE_RATE as f64;
                for (c, slot) in row.iter_mut().take(fusion::PERIMETER_MICS).enumerate() {
                    let diff = c.abs_diff(3);
                    let steps = diff.min(fusion::PERIMETER_MICS - diff);
                    let atten = match steps {
                        0 => 1.0,
                        1 => 0.70,
                        2 => 0.40,
                        _ => 0.25,
                    };
                    let phase = (c as f64) * std::f64::consts::PI / 3.0;
                    *slot =
                        ((2.0 * std::f64::consts::PI * 3500.0 * t + phase).sin() * 8000.0 * atten)
                            .round() as i16;
                }
                // Even if ch6 carries the shadowed ch0 pad, ring-only ignores it.
                row[6] = row[0];
                ch3_ref.push(row[3]);
            }
            let (_cleaned_ref, locked) = lx06.process(&input, &mut last_out);
            assert!(locked, "direct_clean_ref must stay locked");
        }
        assert_eq!(lx06.selected_high_mic(), 3);
        let rms = |xs: &[i16]| -> f64 {
            let sq: f64 = xs.iter().map(|&v| (v as f64) * (v as f64)).sum();
            (sq / xs.len() as f64).sqrt()
        };
        let target_rms = rms(&ch3_ref[128..]);
        let out_rms = rms(&last_out[128..]);
        assert!(
            out_rms > 0.85 * target_rms,
            "LX06 ring-only Pipeline collapsed 180° speech at ch3: target={target_rms:.1} out={out_rms:.1}"
        );
    }
}
