//! PR #96: the Dot2 (`CentreMic`) path must stay sample-identical to `main`.
//!
//! The LX06 ring-only fusion moved the crossover arithmetic out of
//! `ArrayMixer::process` into `crossover_tick`. Read side by side the two are
//! the same operations in the same order, but nothing asserted it, and every
//! acoustic measurement taken before this PR is reusable only while it holds.
//! Three layers, cheapest and strongest first:
//!
//! - A. `reference_main`: the verbatim `main` mixer compiled into the test
//!   build, fed the same input, compared sample by sample.
//! - B. `fusion_golden_main_56b8aa4035f3.txt`: digests produced by running the
//!   `main` code itself (`tools/fusion_golden_gen/gen.sh`). This is the layer
//!   that catches a reference copy "fixed" to match a buggy production change:
//!   the frozen digest did not move.
//! - C. `Pipeline::process` on the Dot2 path against the reference mixer, so
//!   the sub-frame loop and the `mic_frames[..active_mics]` call site are
//!   covered too, not only the mixer.

use super::super::{dealias, speex, Pipeline, FRAME, MIC_CHANNELS, REF_CHANNEL, SPEEX_RATE, TAIL};
use super::golden_scenarios as gs;
use super::reference_main;
use super::{
    centre, lowpass_taps, ArrayMixer, CROSSOVER_HZ, DELAY, NUM_MICS, PERIMETER_MICS, SAMPLE_RATE,
    TAPS,
};

impl gs::Fuse for ArrayMixer {
    fn fuse(&mut self, chans: &[&[i16]], out: &mut [i16]) {
        self.process(chans, out);
    }
    fn clipped(&self) -> u64 {
        self.clipped
    }
}

impl gs::Fuse for reference_main::ArrayMixer {
    fn fuse(&mut self, chans: &[&[i16]], out: &mut [i16]) {
        self.process(chans, out);
    }
    fn clipped(&self) -> u64 {
        self.clipped
    }
}

const FROZEN: &str = include_str!("fusion_golden_main_56b8aa4035f3.txt");

fn first_difference(a: &[i16], b: &[i16]) -> Option<usize> {
    a.iter().zip(b).position(|(x, y)| x != y)
}

/// Layer A. A digest alone would pass or fail as a whole; this keeps the raw
/// outputs so a failure names the first sample that moved.
#[test]
fn layer_a_production_is_sample_identical_to_the_verbatim_main_mixer() {
    let mut compared = 0usize;
    for scenario in gs::scenarios() {
        for (cadence, lens) in gs::cadences() {
            let production = gs::run(&mut ArrayMixer::new(), &scenario, &lens);
            let main = gs::run(&mut reference_main::ArrayMixer::new(), &scenario, &lens);
            if let Some(i) = first_difference(&production.out, &main.out) {
                panic!(
                    "{}/{}: first difference at sample {i}: production {} vs main {}",
                    scenario.name, cadence, production.out[i], main.out[i]
                );
            }
            assert_eq!(
                production.clipped, main.clipped,
                "{}/{}: clamp count moved",
                scenario.name, cadence
            );
            compared += production.out.len();
        }
    }
    assert_eq!(
        compared,
        7 * 3 * gs::SAMPLES,
        "every scenario x cadence ran"
    );
}

/// Layer B. Both the production mixer and the reference copy must reproduce
/// the digests that the `main` code printed when it was compiled and run.
#[test]
fn layer_b_both_mixers_match_the_digests_frozen_from_main_as_compiled() {
    let mut frozen = std::collections::BTreeMap::new();
    for raw in FROZEN.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let key = (
            parts.next().expect("scenario name").to_string(),
            parts.next().expect("cadence name").to_string(),
        );
        assert!(
            frozen.insert(key, line).is_none(),
            "duplicate frozen line {line}"
        );
    }
    for scenario in gs::scenarios() {
        for (cadence, lens) in gs::cadences() {
            let key = (scenario.name.to_string(), cadence.to_string());
            let want = frozen
                .remove(&key)
                .unwrap_or_else(|| panic!("no frozen digest for {}/{}", scenario.name, cadence));
            let reference = gs::run(&mut reference_main::ArrayMixer::new(), &scenario, &lens);
            assert_eq!(
                gs::line(scenario.name, cadence, &reference),
                want,
                "{}/{}: the reference copy no longer behaves like main as compiled (was it edited?)",
                scenario.name,
                cadence
            );
            let production = gs::run(&mut ArrayMixer::new(), &scenario, &lens);
            assert_eq!(
                gs::line(scenario.name, cadence, &production),
                want,
                "{}/{}: the Dot2 mixer drifted from the frozen main digest",
                scenario.name,
                cadence
            );
        }
    }
    assert!(
        frozen.is_empty(),
        "frozen digests with no live scenario: {frozen:?}"
    );
}

/// The geometry the code above is written against. If any of these move,
/// every recorded measurement and every frozen digest is void.
#[test]
fn dot2_geometry_and_taps_are_pinned() {
    assert_eq!((TAPS, DELAY), (33, 16), "33-tap, 1 ms delay");
    assert_eq!((CROSSOVER_HZ, SAMPLE_RATE), (1400.0, 16000.0));
    assert_eq!((NUM_MICS, PERIMETER_MICS, centre::CENTRE), (7, 6, 6));
    let taps = lowpass_taps();
    let dc: f64 = taps.iter().sum();
    assert!((dc - 1.0).abs() < 1e-12, "unit DC gain, got {dc}");
    let mixer = ArrayMixer::new();
    assert!(!mixer.is_ring_only(), "Dot2 default is the centre-mic mode");
    assert_eq!(mixer.selected_high_mic(), centre::CENTRE);
}

/// `mixed.round()` is half away from zero and both clamp edges are exact.
/// With `low_avg == high` the difference ring stays zero, so from tick
/// `DELAY` on `mixed` is the delayed input itself and nothing else.
#[test]
fn crossover_rounds_half_away_from_zero_and_clamps_at_the_edges() {
    const TICKS: usize = TAPS + 4;
    let settle = |value: f64| {
        let mut mixer = ArrayMixer::new();
        let mut last = 0i16;
        for _ in 0..TICKS {
            last = mixer.crossover_tick(value, value);
        }
        (last, mixer.clipped)
    };
    let clipping_ticks = (TICKS - DELAY) as u64;
    assert_eq!(settle(0.5), (1, 0));
    assert_eq!(settle(-0.5), (-1, 0));
    assert_eq!(settle(2.5), (3, 0));
    assert_eq!(settle(-2.5), (-3, 0));
    assert_eq!(
        settle(32_767.4),
        (32_767, 0),
        "rounds down inside the range"
    );
    assert_eq!(settle(32_767.5), (32_767, clipping_ticks));
    assert_eq!(settle(-32_767.5), (-32_768, 0), "i16::MIN is not a clip");
    assert_eq!(settle(-32_768.5), (-32_768, clipping_ticks));
}

/// 9-channel capture blocks: a far-end sawtooth on `ch8`, each microphone
/// hearing it delayed and attenuated plus its own noise, so the cancellers do
/// real work and no two channels are alike. Integer-only, like the scenarios.
fn layer_c_blocks(count: usize) -> Vec<Vec<[i16; 9]>> {
    fn reference_at(t: usize) -> i16 {
        (((t % 400) * 48) as i32 - 9600) as i16
    }
    (0..count)
        .map(|b| {
            let mut state = 0x2545_F491_4F6C_DD1Du64 ^ b as u64;
            (0..4 * FRAME)
                .map(|i| {
                    let t = b * 4 * FRAME + i;
                    let mut frame = [0i16; 9];
                    for (m, slot) in frame.iter_mut().enumerate().take(MIC_CHANNELS) {
                        let echo =
                            reference_at(t.saturating_sub(5 + 11 * m)) as i32 * (3 + m as i32) / 8;
                        let noise = (gs::lcg(&mut state) % 401) as i32 - 200;
                        *slot = (echo + noise).clamp(-32768, 32767) as i16;
                    }
                    frame[REF_CHANNEL] = reference_at(t);
                    frame
                })
                .collect()
        })
        .collect()
}

/// Layer C. The production `Pipeline::process` on the Dot2 path (9-channel
/// block in, four 320-sample sub-frames, seven cancellers, `Dealias`, then
/// `fuse.process`) must equal the same cancellers and `Dealias` feeding the
/// `main` mixer, bit for bit, including the cleaned reference and lock flag.
#[test]
fn layer_c_pipeline_process_dot2_path_is_bit_exact_against_the_main_mixer() {
    let blocks = layer_c_blocks(24);
    let (mut pipeline, _ref_feed) = Pipeline::new(TAIL);
    let mut cancellers: Vec<speex::Canceller> = (0..MIC_CHANNELS)
        .map(|_| speex::Canceller::new(FRAME, TAIL, SPEEX_RATE))
        .collect();
    let cleaner = dealias::Dealias::new();
    let mut reference_mixer = reference_main::ArrayMixer::new();
    let mut frames: Vec<Vec<i16>> = (0..MIC_CHANNELS).map(|_| vec![0i16; FRAME]).collect();

    for (index, block) in blocks.iter().enumerate() {
        let mut production = vec![0i16; block.len()];
        let (ref_production, lock_production) = pipeline.process(block, &mut production);

        let mut main = vec![0i16; block.len()];
        let mut ref_main = Vec::with_capacity(block.len());
        let mut lock_main = true;
        for f in 0..block.len() / FRAME {
            let sub = &block[f * FRAME..(f + 1) * FRAME];
            let raw_ref: Vec<i16> = sub.iter().map(|s| s[REF_CHANNEL]).collect();
            let cleaned = cleaner.clean(&raw_ref);
            if cleaned.state != dealias::LockState::Locked {
                lock_main = false;
            }
            ref_main.extend_from_slice(&cleaned.samples);
            for m in 0..MIC_CHANNELS {
                for (dst, s) in frames[m].iter_mut().zip(sub) {
                    *dst = s[m];
                }
                cancellers[m].process(&mut frames[m], &cleaned.samples);
            }
            let chans: Vec<&[i16]> = frames.iter().map(|v| v.as_slice()).collect();
            reference_mixer.process(&chans, &mut main[f * FRAME..(f + 1) * FRAME]);
        }

        assert_eq!(
            ref_production, ref_main,
            "block {index}: cleaned reference moved"
        );
        assert_eq!(lock_production, lock_main, "block {index}: lock flag moved");
        if let Some(i) = first_difference(&production, &main) {
            panic!(
                "block {index}: fused output differs at sample {i}: production {} vs main {}",
                production[i], main[i]
            );
        }
    }
}
