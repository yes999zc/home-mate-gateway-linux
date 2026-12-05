//! Shared deterministic inputs for the Dot2 (`CentreMic`) mixer regression.
//!
//! Included by BOTH the in-crate tests (`fusion_golden_tests.rs`) and the
//! offline generator (`tools/fusion_golden_gen`), so the frozen digests and
//! the live assertion can never drift apart. Dependency-free on purpose, and
//! integer-only on purpose: no `sin`/`cos`, because libm may differ by one
//! ulp between the machine that froze the digests and the machine that checks
//! them, and a one-LSB input difference would be a false failure. The mixer
//! itself only adds, multiplies, divides and rounds, which IEEE 754 fixes.

/// 64 production sub-frames of 320 samples.
pub const SAMPLES: usize = 20_480;
/// Microphone channels fused on the Dot2 path (`ch6` = physical centre).
pub const CHANNELS: usize = 7;

pub struct Scenario {
    pub name: &'static str,
    /// `CHANNELS` channels of `SAMPLES` samples each.
    pub chans: Vec<Vec<i16>>,
}

/// 64-bit LCG (Knuth constants); every generator derives its own stream.
pub fn lcg(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state >> 33
}

/// A per-channel LCG stream seeded from `seed` and the channel index.
fn noise_channels(seed: u64, range: u64, offset: i32) -> Vec<Vec<i16>> {
    (0..CHANNELS)
        .map(|c| {
            let mut state = seed ^ (c as u64 + 1).wrapping_mul(0x0123_4567_89AB_CDEF);
            (0..SAMPLES)
                .map(|_| (lcg(&mut state) % range) as i32 as i16 - offset as i16)
                .collect()
        })
        .collect()
}

/// Sawtooth at `hz` with the given peak amplitude, from an integer phase
/// accumulator: `-amp + 2*amp*phase/16000`.
fn saw(phase: &mut u32, hz: u32, amp: i32) -> i16 {
    *phase = (*phase + hz) % 16_000;
    (*phase as i64 * 2 * amp as i64 / 16_000 - amp as i64) as i16
}

/// One microphone channel as a function of (channel, sample).
type Signal = Box<dyn Fn(usize, usize) -> i16>;

pub fn scenarios() -> Vec<Scenario> {
    let half = SAMPLES / 2;
    let mut list: Vec<(&'static str, Signal)> = vec![];

    // Unity DC gain and the warm-up transient, with nothing to filter.
    list.push(("silence", Box::new(|_, _| 0)));
    // A step at mid-run: exercises the one-millisecond group delay.
    list.push((
        "dc_step",
        Box::new(move |c, i| {
            if i < half {
                0
            } else {
                (1000 + 37 * c as i32) as i16
            }
        }),
    ));
    // The same coherent wave on all seven channels: low band must pass it.
    let mut phase = 0u32;
    let coherent: Vec<i16> = (0..SAMPLES).map(|_| saw(&mut phase, 300, 8000)).collect();
    list.push(("coherent_saw_300hz", {
        let coherent = coherent.clone();
        Box::new(move |_, i| coherent[i])
    }));
    // Only the centre mic carries energy, above the crossover.
    list.push((
        "centre_4khz_square",
        Box::new(|c, i| {
            if c != 6 {
                return 0;
            }
            if (i / 2) % 2 == 0 {
                12_000
            } else {
                -12_000
            }
        }),
    ));
    // Different period and amplitude per channel: arbitrary relative phase.
    list.push((
        "staggered_saw",
        Box::new(|c, i| {
            let period = 7 + 3 * c;
            let amp = 2000 + 1500 * c;
            ((i % period) as i64 * 2 * amp as i64 / period as i64 - amp as i64) as i16
        }),
    ));

    let mut built: Vec<Scenario> = list
        .into_iter()
        .map(|(name, signal)| Scenario {
            name,
            chans: (0..CHANNELS)
                .map(|c| (0..SAMPLES).map(|i| signal(c, i)).collect())
                .collect(),
        })
        .collect();
    // Full-scale independent noise per channel: both clamps and `clipped`.
    built.push(Scenario {
        name: "noise_fullscale",
        chans: (0..CHANNELS)
            .map(|c| {
                let mut state = 0x9E37_79B9_7F4A_7C15 ^ (c as u64 + 1);
                (0..SAMPLES)
                    .map(|_| lcg(&mut state) as u16 as i16)
                    .collect()
            })
            .collect(),
    });
    // Values in [-3, 3]: the output is decided by `.round()` alone.
    built.push(Scenario {
        name: "small_amplitude_rounding",
        chans: noise_channels(0x51ED_2701, 7, 3),
    });
    built
}

/// Repeat `pattern` until it covers exactly `total` (the last block is cut).
fn fit(pattern: &[usize], total: usize) -> Vec<usize> {
    let mut lens = Vec::new();
    let mut left = total;
    while left > 0 {
        let n = pattern[lens.len() % pattern.len()].min(left);
        lens.push(n);
        left -= n;
    }
    lens
}

/// Block lengths each scenario is fed with. `prod320` is the production
/// cadence; `uneven` hits the ring wrap (33/34), the warm-up boundary (17)
/// and single-sample blocks.
pub fn cadences() -> Vec<(&'static str, Vec<usize>)> {
    vec![
        ("prod320", vec![320; SAMPLES / 320]),
        ("block1280", vec![1280; SAMPLES / 1280]),
        (
            "uneven",
            fit(
                &[1, 16, 17, 33, 34, 2, 31, 320, 127, 640, 3, 5, 7, 9, 11, 13],
                SAMPLES,
            ),
        ),
    ]
}

/// What a mixer under test must be able to do; implemented for the
/// production `ArrayMixer` and for the verbatim `main` copy alike.
pub trait Fuse {
    fn fuse(&mut self, chans: &[&[i16]], out: &mut [i16]);
    fn clipped(&self) -> u64;
}

pub struct Run {
    pub out: Vec<i16>,
    pub clipped: u64,
    pub anchors: [i16; 4],
    /// FNV-1a 64 of the output samples, little-endian, lowercase hex.
    pub digest: String,
}

pub fn run<M: Fuse>(mixer: &mut M, scenario: &Scenario, lens: &[usize]) -> Run {
    let refs: Vec<&[i16]> = scenario.chans.iter().map(|c| c.as_slice()).collect();
    assert_eq!(refs.len(), CHANNELS, "scenario channel count");
    let mut out = vec![0i16; SAMPLES];
    let mut at = 0usize;
    for &n in lens {
        let chans: Vec<&[i16]> = refs.iter().map(|c| &c[at..at + n]).collect();
        mixer.fuse(&chans, &mut out[at..at + n]);
        at += n;
    }
    assert_eq!(at, SAMPLES, "cadence must cover every sample");
    let bytes: Vec<u8> = out.iter().flat_map(|s| s.to_le_bytes()).collect();
    Run {
        anchors: [out[0], out[SAMPLES / 2], out[12_345], out[SAMPLES - 1]],
        digest: fnv1a_hex(&bytes),
        clipped: mixer.clipped(),
        out,
    }
}

/// One fixture line: `name cadence digest clipped a0 a1 a2 a3`.
pub fn line(name: &str, cadence: &str, run: &Run) -> String {
    format!(
        "{name} {cadence} {} {} {} {} {} {}",
        run.digest, run.clipped, run.anchors[0], run.anchors[1], run.anchors[2], run.anchors[3]
    )
}

/// FNV-1a 64, lowercase hex. Same arithmetic as the firmware wire helper,
/// restated here so this file stays dependency-free for the generator.
pub fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}
