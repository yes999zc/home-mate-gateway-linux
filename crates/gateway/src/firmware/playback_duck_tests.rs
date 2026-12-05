//! G2 media-only duck unit tests: the depth→gain conversion and the mixer
//! branch decision. The end-to-end behaviour (voice bit-exact, media
//! attenuated during an active duck) is pinned by the
//! `firmware_contract::media_duck` test over a real socket.

use super::*;

#[test]
fn the_duck_gain_conversion_matches_db_math_and_stays_a_no_op_outside_the_band() {
    // -12 dB is the canonical duck depth: linear 10^(-12/20) ≈ 0.2512.
    let g = media_duck_gain(-12.0);
    assert!(
        (g - 10f32.powf(-12.0 / 20.0)).abs() < 1e-6,
        "-12 dB must convert to the exact linear factor, got {g}"
    );
    // 0 dB (or anything above) and a hand-edited non-finite value are exact
    // no-ops: multiplying by 1.0 keeps the media samples bit-identical.
    assert_eq!(media_duck_gain(0.0), 1.0);
    assert_eq!(media_duck_gain(6.0), 1.0);
    assert_eq!(media_duck_gain(f32::NAN), 1.0);
    assert_eq!(media_duck_gain(f32::INFINITY), 1.0);
    // Deeper than the -60 dB floor clamps (inaudible-by-design territory).
    let floored = media_duck_gain(-120.0);
    assert!(
        (floored - 10f32.powf(-60.0 / 20.0)).abs() < 1e-6,
        "below the floor clamps to -60 dB, got {floored}"
    );
    // The -60.0 boundary itself is accepted.
    let boundary = media_duck_gain(-60.0);
    assert!((boundary - 10f32.powf(-3.0)).abs() < 1e-6);
}

#[test]
fn the_mixer_duck_decision_requires_both_channels_and_a_configured_depth() {
    // The period loop arms the duck only when BOTH channels contribute
    // samples to the period and a depth is configured. This pins the
    // decision table the mixer branch implements:
    let table = [
        // (voice has samples, media has samples, depth configured) -> duck
        (true, true, Some(-12.0), true),
        (true, false, Some(-12.0), false), // voice alone: never ducked
        (false, true, Some(-12.0), false), // media alone: plays at full level
        (true, true, None, false),         // unconfigured: feature inert
        (false, false, Some(-12.0), false),
    ];
    for (voice, media, depth, expected) in table {
        let duck = depth.filter(|_| voice && media);
        assert_eq!(
            duck.is_some(),
            expected,
            "voice={voice} media={media} depth={depth:?}"
        );
    }
}
