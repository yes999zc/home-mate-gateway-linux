// VERBATIM COPY of home-mate-gateway-linux main @ 56b8aa4035f3 — do not edit by hand.
//
// Source: crates/gateway/src/firmware/aec/fusion.rs lines 15..119 (blob 69cb2623b6465f39b5fc1484d9a36a402779bcfb), the
// constants, lowpass_taps, ArrayMixer, process and its Default impl, before PR #96
// moved the crossover arithmetic into crossover_tick for the LX06 ring-only fusion.
// The Dot2 (CentreMic) path must stay sample-identical to this code:
// fusion_golden_tests.rs asserts it on every CI matrix, and every acoustic
// measurement taken before #96 is reusable only while it holds.
//
// Verify, or regenerate the frozen digests: tools/fusion_golden_gen/gen.sh --check

const TAPS: usize = 33;
const DELAY: usize = TAPS / 2; // 16 samples = 1ms @16k
const CROSSOVER_HZ: f64 = 1400.0;
const SAMPLE_RATE: f64 = 16000.0;
const NUM_MICS: usize = 7;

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
    lowpass: [f64; TAPS],
    centre: [f64; TAPS],
    difference: [f64; TAPS],
    next: usize,
    pub clipped: u64,
}

impl ArrayMixer {
    pub fn new() -> ArrayMixer {
        ArrayMixer {
            lowpass: lowpass_taps(),
            centre: [0.0; TAPS],
            difference: [0.0; TAPS],
            next: 0,
            clipped: 0,
        }
    }

    /// Fuse `NUM_MICS` equal-length channels (post-AEC cleaned mics) into
    /// `out`. Channel 6 is the centre microphone by the array geometry
    /// (beamformer.go constants on this board).
    pub fn process(&mut self, chans: &[&[i16]], out: &mut [i16]) {
        assert_eq!(chans.len(), NUM_MICS, "seven mic channels");
        assert_eq!(chans[0].len(), out.len(), "block length");
        let centre_ch = &chans[centre::CENTRE];
        for i in 0..out.len() {
            let mut sum = 0f64;
            for ch in chans {
                sum += ch[i] as f64;
            }
            let centre = centre_ch[i] as f64;
            self.centre[self.next] = centre;
            self.difference[self.next] = sum / NUM_MICS as f64 - centre;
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
                out[i] = 32767;
                self.clipped += 1;
            } else if sample < -32768.0 {
                out[i] = -32768;
                self.clipped += 1;
            } else {
                out[i] = sample as i16;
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
