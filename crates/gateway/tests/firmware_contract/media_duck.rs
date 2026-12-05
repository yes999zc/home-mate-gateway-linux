//! G2 media-only duck contract: with an acoustics `media_duck_db` depth
//! configured, the MEDIA path attenuates by exactly that factor while a
//! voice (TTS) stream overlaps it, and the VOICE contribution stays
//! bit-exact — the duck never touches it. Unconfigured acoustics (the
//! default) never change the mixer at all, and media playing ALONE is never
//! ducked even when a depth is armed — with one P1 exception: while a voice
//! TURN is active (wake/listening/hearing/thinking, no TTS samples yet), the
//! same media-only attenuation arms so a user speaking over music ducks it
//! without any TTS in flight, and "idle" restores the full level.

use crate::support::*;
use base64::Engine as _;
use home_mate_device_gateway::firmware::{level_to_gain, FirmwareConfig};
use home_mate_device_gateway::protocol::{
    AudioMeta, ConfigBlock, ConfigReceiptStatus, CoreFrame, GatewayFrame, PROTOCOL_MIN_VERSION,
    PROTOCOL_VERSION,
};
use std::sync::{Arc, Mutex};

const PERIOD: usize = 2048;
const MEDIA_PERIODS: usize = 24;
const VOICE_PERIODS: usize = 16;
/// Pure-media play length for the turn-duck test.
const TURN_MEDIA_PERIODS: usize = 10;
const MEDIA_AMP: i32 = 8000;
const VOICE_AMP: i32 = 5000;
/// The canonical G2 duck depth.
const DUCK_DB: f32 = -12.0;

/// Same gain law as the mixer: default level 100, acoustics mix_gain 1.0.
fn period_gain() -> f32 {
    level_to_gain(100)
}

/// The exact i16 the mixer produces for one combined sample class
/// `k/32768 * gain * 32767`, truncated. `k` is an exact dyadic fraction in
/// f32, so this replicates the mixer arithmetic bit-for-bit.
fn expected_sample(k: f32) -> i16 {
    ((k / 32768.0) * period_gain() * 32767.0) as i16
}

/// A square wave; media uses a 4-sample period and voice a 2-sample period
/// so the overlap carries all four sum classes (±(8000+5000), ±(8000−5000)).
fn duck_wav(total: usize, amp: i16, half_period: usize) -> Vec<u8> {
    let mut w = Vec::with_capacity(44 + total * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + total as u32 * 2).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&48_000u32.to_le_bytes());
    w.extend_from_slice(&96_000u32.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(total as u32 * 2).to_le_bytes());
    for i in 0..total {
        let s = if (i / half_period).is_multiple_of(2) {
            amp
        } else {
            -amp
        };
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

fn play_on(task: &str, wav: &[u8], channel: &str) -> CoreFrame {
    CoreFrame::Play {
        task_id: task.into(),
        device: "dot2-d".into(),
        content_ref: "test".into(),
        audio: AudioMeta {
            format: "wav".into(),
            sample_rate: 48_000,
            channels: 1,
        },
        audio_b64: Some(base64::engine::general_purpose::STANDARD.encode(wav)),
        channel: Some(channel.to_string()),
        text: None,
        simulated_ms: None,
        barge_in: None,
    }
}

/// Distinct values of a sample window (fades and silence excluded by the
/// caller's window choice).
fn value_set(samples: &[i16]) -> Vec<i16> {
    let mut v = samples.to_vec();
    v.sort_unstable();
    v.dedup();
    v
}

/// One deterministic playback schedule, written period by period through
/// the fake DAC gate: 3 media-only periods, then a 16-period media+voice
/// overlap, then 4 more media-only periods (media 24 periods, voice 16).
/// Returns the non-zero DAC samples in write order — real square-wave sums
/// are never zero, so filtering zeros leaves exactly the 24 real periods.
async fn run_schedule(
    core: &FakeCore,
    probes: &Arc<Mutex<Probes>>,
    gate_tx: &std::sync::mpsc::Sender<()>,
) -> Vec<i16> {
    let media = duck_wav(MEDIA_PERIODS * PERIOD, MEDIA_AMP as i16, 2);
    let voice = duck_wav(VOICE_PERIODS * PERIOD, VOICE_AMP as i16, 1);

    probes.lock().unwrap().all_samples.clear();
    core.send(&play_on("duck-media", &media, "media")).await;
    core.until(|f| {
        matches!(f, GatewayFrame::PlayReceipt { task_id, stage, .. } if task_id == "duck-media" && stage == "sent")
    })
    .await;
    // The `sent` receipt fires AFTER the decoded samples are queued, so each
    // released permit is exactly one full period.
    for _ in 0..3 {
        write_one_period(probes, gate_tx).await;
    }
    core.send(&play_on("duck-voice", &voice, "voice")).await;
    core.until(|f| {
        matches!(f, GatewayFrame::PlayReceipt { task_id, stage, .. } if task_id == "duck-voice" && stage == "sent")
    })
    .await;
    for _ in 0..(MEDIA_PERIODS - 3 + VOICE_PERIODS) {
        write_one_period(probes, gate_tx).await;
    }
    let _ = core
        .until(
            |f| matches!(f, GatewayFrame::PlayFinished { task_id, .. } if task_id == "duck-voice"),
        )
        .await;
    let _ = core
        .until(
            |f| matches!(f, GatewayFrame::PlayFinished { task_id, .. } if task_id == "duck-media"),
        )
        .await;

    let all: Vec<i16> = probes.lock().unwrap().all_samples.to_vec();
    let real: Vec<i16> = all.into_iter().filter(|&s| s != 0).collect();
    // 24 real periods, minus the handful of fade-edge samples that truncate
    // to exactly zero (media/voice fade-in heads and fade-out tails).
    assert!(
        real.len() >= MEDIA_PERIODS * PERIOD - 16 && real.len() <= MEDIA_PERIODS * PERIOD,
        "expected ~24 real periods, got {}",
        real.len()
    );
    real
}

/// Boot one firmware with the SAME acoustics in both runs (so the period
/// gain matches), optionally adding the duck depth. Returns the fake core,
/// the period-permit sender and the probes.
async fn boot(
    tag: &str,
    duck_db: Option<f32>,
) -> (
    Arc<FakeCore>,
    std::sync::mpsc::Sender<()>,
    Arc<Mutex<Probes>>,
) {
    let probes = Arc::new(Mutex::new(Probes::default()));
    let (hw, _btn) = FakeHardware::new(probes.clone());
    // Park every real-audio write BEFORE the firmware starts: each permit is
    // then exactly one period (silence-clock writes bypass the gate).
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    hw.write_gate.lock().unwrap().replace(gate_rx);
    let sd = state_dir(tag);
    let (core, port) = spawn_fake_core().await;
    let cfg = FirmwareConfig {
        core_addr: format!("127.0.0.1:{port}"),
        state_dir: sd,
        loudness: false,
        ..Default::default()
    };
    spawn_firmware(cfg, Arc::new(hw));
    let _hello = core.recv().await;
    core.send(&CoreFrame::HelloAck {
        protocol: PROTOCOL_VERSION,
        min_protocol: PROTOCOL_MIN_VERSION,
        core_version: "test".into(),
        supported_versions: vec![],
        capabilities: vec!["config_apply_v2".into()],
        generation: 1,
    })
    .await;
    let op = format!("duck-ac-{tag}");
    let mut values = serde_json::json!({
        "volume_cap": 1.0,
        "mix_gain": 1.0,
        "onset_threshold_dbfs": -40.0
    });
    if let Some(db) = duck_db {
        values["media_duck_db"] = serde_json::json!(db);
    }
    core.send(&CoreFrame::ConfigApply {
        device: "dot2-d".into(),
        core_node_id: "core-1".into(),
        data_epoch: 1,
        application_id: format!("app-{op}"),
        operation_id: op.clone(),
        desired_revision: 1,
        block_generation: 1,
        block: ConfigBlock::Acoustics,
        schema_version: 1,
        block_hash: format!("hash-{op}"),
        expected_gateway_boot_id: None,
        expected_state_revision: None,
        capability_fingerprint: None,
        values,
    })
    .await;
    let receipt = core
        .until(|f| {
            matches!(f, GatewayFrame::ConfigReceipt { operation_id, .. } if operation_id == &op)
        })
        .await;
    let GatewayFrame::ConfigReceipt {
        status,
        active_values,
        ..
    } = receipt
    else {
        unreachable!();
    };
    assert_eq!(status, ConfigReceiptStatus::Active);
    if let Some(db) = duck_db {
        assert_eq!(
            active_values.as_ref().and_then(|v| v.get("media_duck_db")),
            Some(&serde_json::json!(db)),
            "the active acoustics must echo the configured duck depth"
        );
    }
    (core, gate_tx, probes)
}

#[tokio::test]
async fn the_media_duck_attenuates_only_the_media_path_during_voice() {
    let t8k = expected_sample(MEDIA_AMP as f32);
    let t13k = expected_sample((MEDIA_AMP + VOICE_AMP) as f32);
    let t3k = expected_sample((MEDIA_AMP - VOICE_AMP) as f32);
    let g = 10f32.powf(DUCK_DB / 20.0);
    // Ducked overlap classes: the voice term is untouched, the media term
    // (±8000) is multiplied by the duck gain.
    let t13k_duck = expected_sample(MEDIA_AMP as f32 * g + VOICE_AMP as f32);
    let t3k_duck = expected_sample(MEDIA_AMP as f32 * g - VOICE_AMP as f32);
    let t8k_duck = expected_sample(MEDIA_AMP as f32 * g);

    // --- Run A: acoustics configured WITHOUT a duck depth (today's default).
    let (core_a, gate_a, probes_a) = boot("duck-off", None).await;
    let a = run_schedule(&core_a, &probes_a, &gate_a).await;

    // Windows stay well clear of the period-edge fades (240 in / 480 out).
    let solo_a = value_set(&a[PERIOD + 256..3 * PERIOD - 256]);
    let overlap_a = value_set(&a[6 * PERIOD + 256..18 * PERIOD - 256]);
    let solo_again_a = value_set(&a[21 * PERIOD + 256..23 * PERIOD - 256]);
    assert_eq!(
        solo_a,
        vec![-t8k, t8k],
        "media alone must play at the full period gain: {solo_a:?}"
    );
    assert_eq!(
        overlap_a,
        vec![-t13k, -t3k, t3k, t13k],
        "overlap must carry the four full-amplitude sums: {overlap_a:?}"
    );
    assert_eq!(
        solo_again_a,
        vec![-t8k, t8k],
        "media after the voice ended must be back at full gain: {solo_again_a:?}"
    );

    // --- Run B: the same acoustics WITH media_duck_db = -12 dB.
    let (core_b, gate_b, probes_b) = boot("duck-on", Some(DUCK_DB)).await;
    let b = run_schedule(&core_b, &probes_b, &gate_b).await;

    let solo_b = value_set(&b[PERIOD + 256..3 * PERIOD - 256]);
    let overlap_b = value_set(&b[6 * PERIOD + 256..18 * PERIOD - 256]);
    let solo_again_b = value_set(&b[21 * PERIOD + 256..23 * PERIOD - 256]);

    // Media ALONE is never ducked, even with a depth armed, and the solo
    // windows are bit-identical across the two runs.
    assert_eq!(
        solo_b,
        vec![-t8k, t8k],
        "an armed duck must not touch solo media: {solo_b:?}"
    );
    assert_eq!(
        solo_b, solo_a,
        "solo media must be bit-identical across runs"
    );
    assert_eq!(
        solo_again_b,
        vec![-t8k, t8k],
        "media after the voice ended must be back at full gain: {solo_again_b:?}"
    );

    // The overlap now carries the ducked media classes (sorted): the media
    // term shrank to ±8000·g ≈ ±2010, so the classes are ±(2010+5000) and
    // ±(2010−5000) — note 8000·g − 5000 is NEGATIVE.
    assert_eq!(
        overlap_b,
        vec![-t13k_duck, t3k_duck, -t3k_duck, t13k_duck],
        "overlap must carry the ducked media sums: {overlap_b:?}"
    );

    // VOICE BIT-EXACTNESS: inside the overlap the run-to-run delta is
    // EXACTLY the media term's delta — the voice term (±5000) cancels — and
    // the intra-run voice delta (t13k − t3k) is the same in both runs.
    assert_eq!(
        t13k_duck - t3k_duck,
        t13k - t3k,
        "the voice delta inside the overlap must be identical across runs"
    );
    let media_term_delta = t8k_duck - t8k;
    let overlap_delta = t13k_duck - t13k;
    assert!(
        (overlap_delta - media_term_delta).abs() <= 2,
        "the overlap change must equal the media term's change (±2 truncation): {overlap_delta} vs {media_term_delta}"
    );
}

/// Play `TURN_MEDIA_PERIODS` of pure media on the media channel and return
/// the non-zero DAC samples (zero-filtered, so each period loses at most the
/// one fade-tip sample that truncates to exactly zero).
async fn render_pure_media(
    core: &FakeCore,
    probes: &Arc<Mutex<Probes>>,
    gate_tx: &std::sync::mpsc::Sender<()>,
    task: &str,
) -> Vec<i16> {
    let media = duck_wav(TURN_MEDIA_PERIODS * PERIOD, MEDIA_AMP as i16, 2);
    probes.lock().unwrap().all_samples.clear();
    core.send(&play_on(task, &media, "media")).await;
    core.until(|f| {
        matches!(f, GatewayFrame::PlayReceipt { task_id, stage, .. } if task_id == task && stage == "sent")
    })
    .await;
    // The FIRST released permit may complete the silence write parked before
    // the play landed, so periods+1 audio writes need periods+2 permits.
    for _ in 0..(TURN_MEDIA_PERIODS + 2) {
        write_one_period(probes, gate_tx).await;
    }
    let _ = core
        .until(|f| matches!(f, GatewayFrame::PlayFinished { task_id, .. } if task_id == task))
        .await;
    let all: Vec<i16> = probes.lock().unwrap().all_samples.to_vec();
    all.into_iter().filter(|&s| s != 0).collect()
}

/// P1 turn duck: a voice TURN with no TTS samples at all (C3's
/// media_wake_slice answers with silence) must still duck pure media while
/// the conversation window is open, and "idle" must restore the full level.
/// The turn rides the SAME `media_duck_db` depth as the overlap path — no
/// new configuration, and the voice path is untouched (it is silent here).
#[tokio::test]
async fn an_active_voice_turn_ducks_pure_media_until_idle() {
    let t8k = expected_sample(MEDIA_AMP as f32);
    let g = 10f32.powf(DUCK_DB / 20.0);
    let t8k_duck = expected_sample(MEDIA_AMP as f32 * g);
    let (core, gate, probes) = boot("turn-duck", Some(DUCK_DB)).await;

    // Turn ACTIVE: "listening" is the open follow window a no-TTS turn
    // holds. Frames are handled in order, so the Stop receipt below proves
    // the north loop already recorded the state — led_state is
    // Some("listening") before the first period is written, without any
    // sleep-based race.
    core.send(&CoreFrame::AssistantState {
        device: "dot2-d".into(),
        state: "listening".into(),
    })
    .await;
    stop_barrier(&core).await;
    let ducked = render_pure_media(&core, &probes, &gate, "turn-media-1").await;
    // Window well clear of the edge fades (240 in / 480 out) and of the
    // ≤2-sample shift the zero filter makes at each fade tip.
    let window = value_set(&ducked[PERIOD + 256..(TURN_MEDIA_PERIODS - 1) * PERIOD - 256]);
    assert_eq!(
        window,
        vec![-t8k_duck, t8k_duck],
        "pure media during an active voice turn must render at the duck depth: {window:?}"
    );

    // Turn OVER: "idle" restores the full level bit-for-bit.
    core.send(&CoreFrame::AssistantState {
        device: "dot2-d".into(),
        state: "idle".into(),
    })
    .await;
    stop_barrier(&core).await;
    let restored = render_pure_media(&core, &probes, &gate, "turn-media-2").await;
    let window = value_set(&restored[PERIOD + 256..(TURN_MEDIA_PERIODS - 1) * PERIOD - 256]);
    assert_eq!(
        window,
        vec![-t8k, t8k],
        "media after the turn went idle must be back at full gain: {window:?}"
    );
}
