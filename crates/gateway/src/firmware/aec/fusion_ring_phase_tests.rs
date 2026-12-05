//! PR #96 bench 8.3.1: quantify the ring high-band cross-fade between two
//! microphones that are not delay-aligned.
//!
//! The LX06 360-degree fix switches the high-band source between perimeter
//! mics with a 10 ms raised-cosine cross-fade. A ring of a few centimetres
//! radius gives a few samples of inter-mic delay, which at 3.5 kHz is a large
//! fraction of a period, so two mics can be close to antiphase and the fade
//! between them dips. The plan asks for that dip depth and duration to be
//! quantified before any in-room run; this is that measurement.
//!
//! Inputs are literal-integer samples of a 3.5 kHz tone (no `sin` at run
//! time), so the printed numbers are identical on every machine.

use super::{ArrayMixer, CROSSFADE_SAMPLES, PERIMETER_MICS};

/// 64-point sine at amplitude 12000.
const SINE: [i16; 64] = [
    0, 1176, 2341, 3483, 4592, 5657, 6667, 7613, 8485, 9276, 9978, 10583, 11087, 11483, 11769,
    11942, 12000, 11942, 11769, 11483, 11087, 10583, 9978, 9276, 8485, 7613, 6667, 5657, 4592,
    3483, 2341, 1176, 0, -1176, -2341, -3483, -4592, -5657, -6667, -7613, -8485, -9276, -9978,
    -10583, -11087, -11483, -11769, -11942, -12000, -11942, -11769, -11483, -11087, -10583, -9978,
    -9276, -8485, -7613, -6667, -5657, -4592, -3483, -2341, -1176,
];

/// 3.5 kHz at 16 kHz on a 64-point table is exactly 14 table steps per sample.
const STEP: usize = 14;

fn tone(delay: usize, n: usize) -> Vec<i16> {
    (0..n)
        .map(|i| SINE[(STEP * (i + 64 - delay)) % 64])
        .collect()
}

/// Forced switch with `chans[0]` = the undelayed tone and `chans[1]` = the
/// same tone delayed, returning the high-band mix across the 10 ms fade.
fn crossfade(delay: usize) -> Vec<f64> {
    let n = CROSSFADE_SAMPLES + 4;
    let prev = tone(0, n);
    let active = tone(delay, n);
    let mut mixer = ArrayMixer::new_ring_only();
    // A switch starts the fade; the external lock keeps the selector from
    // evaluating hops, so what is measured is the fade itself.
    mixer.set_external_high_mic(1);
    let chans: Vec<&[i16]> = (0..PERIMETER_MICS)
        .map(|c| {
            if c == 0 {
                prev.as_slice()
            } else {
                active.as_slice()
            }
        })
        .collect();
    (0..CROSSFADE_SAMPLES)
        .map(|i| mixer.ring.high_sample(&chans, i))
        .collect()
}

/// Peak |x| in the five-sample window centred on `i`. The tone period is
/// 32/7 samples, so every such window contains a near-peak.
fn window_peak(x: &[f64], i: usize, n: usize) -> f64 {
    let lo = i.saturating_sub(2);
    let hi = (i + 2).min(n - 1);
    x[lo..=hi].iter().fold(0.0f64, |m, v| m.max(v.abs()))
}

/// The weight sequence itself: a full 160-sample raised cosine, monotone, and
/// a convex combination (no gain bump in the middle of a switch).
#[test]
fn crossfade_weights_are_the_documented_raised_cosine() {
    let signal = vec![16384i16; CROSSFADE_SAMPLES];
    let zero = vec![0i16; CROSSFADE_SAMPLES];
    let mut to_active = ArrayMixer::new_ring_only();
    to_active.set_external_high_mic(1);
    // prev = 0, active = 1: the mix is w, the weight of the incoming mic.
    let act: Vec<&[i16]> = (0..PERIMETER_MICS)
        .map(|c| {
            if c == 1 {
                signal.as_slice()
            } else {
                zero.as_slice()
            }
        })
        .collect();
    let mut from_active = ArrayMixer::new_ring_only();
    from_active.set_external_high_mic(1);
    // prev = 0, active = 1: the mix is (1 - w), the weight of the outgoing mic.
    let prev: Vec<&[i16]> = (0..PERIMETER_MICS)
        .map(|c| {
            if c == 0 {
                signal.as_slice()
            } else {
                zero.as_slice()
            }
        })
        .collect();
    for i in 0..CROSSFADE_SAMPLES {
        let w = to_active.ring.high_sample(&act, i) / 16384.0;
        let keep = from_active.ring.high_sample(&prev, i) / 16384.0;
        let p = (i + 1) as f64 / CROSSFADE_SAMPLES as f64;
        let want = 0.5 * (1.0 - (std::f64::consts::PI * p).cos());
        assert!((w - want).abs() < 1e-12, "sample {i}: w={w} want={want}");
        assert!((w + keep - 1.0).abs() < 1e-12, "sample {i}: not convex");
        if i + 1 < CROSSFADE_SAMPLES {
            let next = 0.5
                * (1.0 - (std::f64::consts::PI * (i + 2) as f64 / CROSSFADE_SAMPLES as f64).cos());
            assert!(next >= want, "the ramp must be monotone at {i}");
        }
    }
    assert!(to_active.ring.high_sample(&act, 0) >= 0.0);
}

/// The measurement the plan asked for: dip depth and duration for 0..4 samples
/// of inter-mic delay at 3.5 kHz, i.e. 0, 78.75, 157.5, 236.25 and 315 degrees
/// of relative phase.
#[test]
fn ring_crossfade_dip_is_quantified_for_undelayed_microphone_pairs() {
    let n = CROSSFADE_SAMPLES;
    let reference: Vec<f64> = tone(0, n + 4).iter().map(|s| *s as f64).collect();
    let ref_peak = (2..n + 2)
        .map(|i| window_peak(&reference, i, n + 4))
        .fold(f64::INFINITY, f64::min);
    assert!(
        ref_peak > 11_000.0,
        "single-mic window peak too low: {ref_peak}"
    );

    println!("PR #96 bench 8.3.1 - 10 ms cross-fade, same 3.5 kHz tone on both mics");
    println!("delay_samples  relative_phase_deg  dip_dB  below_minus3dB_ms");
    let mut worst = (0usize, f64::INFINITY, 0usize);
    for delay in 0..=4usize {
        let mixed = crossfade(delay);
        let ratio = |i: usize| window_peak(&mixed, i, n) / ref_peak;
        let dip_db = 20.0 * (2..n - 2).map(ratio).fold(f64::INFINITY, f64::min).log10();
        let below = (2..n - 2)
            .filter(|&i| ratio(i) < 10f64.powf(-3.0 / 20.0))
            .count();
        println!(
            "{delay:>13}  {:>18.2}  {dip_db:>6.2}  {:>16.3}",
            (2.0 * std::f64::consts::PI * STEP as f64 * delay as f64 / 64.0).to_degrees(),
            below as f64 * 1000.0 / 16_000.0
        );
        if dip_db < worst.1 {
            worst = (delay, dip_db, below);
        }
        if delay == 0 {
            assert!(
                dip_db.abs() < 0.1,
                "an aligned pair must fade losslessly, got {dip_db:.2} dB"
            );
        } else {
            assert!(
                dip_db < -0.5,
                "delay {delay} must show the phase dip, got {dip_db:.2} dB"
            );
        }
    }

    let (delay, dip_db, below) = worst;
    let ms = below as f64 * 1000.0 / 16_000.0;
    assert_eq!(delay, 2, "the worst relative phase is two samples of delay");
    assert!(
        (-16.0..-12.0).contains(&dip_db),
        "worst dip {dip_db:.2} dB is outside the quantified band"
    );
    assert!(ms <= 6.0, "worst dip lasts {ms:.2} ms below -3 dB");
}
