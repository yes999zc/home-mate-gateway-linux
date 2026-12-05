//! Issue #95 / PR #96: the LX06 shared-playback audio-EQ regime
//! (`playback_releases_when_idle() == true`, `--loudness-bass 0.0`).
//!
//! `config_apply_v2.rs` already proves `curve: "off"` is a bit-exact
//! passthrough there, both when applied and after a cold boot. Its doc comment
//! also promised a toggle back to active EQ that the body never performed.
//! These are the missing legs, in their own file because that one sits three
//! lines under the line gate:
//!
//! - `off -> custom -> off`: active DSP really runs between two passthroughs,
//!   and the second passthrough is bit-exact again (no filter state left over).
//! - a cold boot into a persisted ACTIVE curve runs the saved bands instead of
//!   quietly falling back to passthrough.
//!
//! Not evidence for the ring mixer: with default features these run the LX06
//! configuration on Dot2-compiled audio paths. That is adequate for the EQ
//! stage, which is all this file is about.

use crate::support::*;
use home_mate_device_gateway::firmware::FirmwareConfig;
use home_mate_device_gateway::protocol::{
    ConfigBlock, ConfigReceiptStatus, CoreFrame, GatewayFrame, PROTOCOL_VERSION,
};
use serde_json::json;
use std::sync::{Arc, Mutex};

type ProbesShared = Arc<Mutex<Probes>>;

fn bands() -> serde_json::Value {
    json!([
        { "freq": 125.0, "gain_db": -9.0, "q": 1.2 },
        { "freq": 1000.0, "gain_db": 12.0, "q": 1.4 }
    ])
}

/// Boots the firmware on the LX06 shared-playback regime (idle release, no
/// bass shelf) against a fake core and completes the v2 handshake.
async fn boot_lx06(sd: &std::path::Path, loudness: bool) -> (Arc<FakeCore>, ProbesShared) {
    let probes: ProbesShared = Arc::new(Mutex::new(Probes::default()));
    let (mut hw, _btn) = FakeHardware::new(probes.clone());
    hw.release_idle = true;
    let (core, port) = spawn_fake_core().await;
    let cfg = FirmwareConfig {
        core_addr: format!("127.0.0.1:{port}"),
        state_dir: sd.to_path_buf(),
        model: "LX06".into(),
        loudness,
        loudness_bass: 0.0,
        ..Default::default()
    };
    spawn_firmware(cfg, Arc::new(hw));
    handshake_v2(&core).await;
    (core, probes)
}

async fn handshake_v2(core: &FakeCore) {
    let hello = core.recv().await;
    let GatewayFrame::Hello {
        protocol,
        supported_versions,
        devices,
        ..
    } = hello
    else {
        panic!("expected hello, got {hello:?}");
    };
    assert_eq!(protocol, PROTOCOL_VERSION);
    assert_eq!(supported_versions, vec![0, 2]);
    assert!(
        devices[0]
            .capabilities
            .iter()
            .any(|c| c == "config_apply_v2"),
        "the LX06 must advertise config_apply_v2"
    );
    core.send(&CoreFrame::HelloAck {
        protocol: 2,
        min_protocol: 0,
        supported_versions: vec![0, 2],
        capabilities: vec!["config_apply_v2".into()],
        core_version: "test-v2".into(),
        generation: 1,
    })
    .await;
}

/// Plays `wav` and returns the non-zero samples the hardware wrote.
async fn play_and_capture(
    core: &FakeCore,
    probes: &ProbesShared,
    task: &str,
    wav: &[u8],
) -> Vec<i16> {
    probes.lock().unwrap().all_samples.clear();
    core.send(&play_frame(task, wav, None)).await;
    let _ = core
        .until(|f| matches!(f, GatewayFrame::PlayFinished { task_id, .. } if task_id == task))
        .await;
    probes
        .lock()
        .unwrap()
        .all_samples
        .iter()
        .copied()
        .filter(|&s| s != 0)
        .collect()
}

/// Sends one `ConfigApply(AudioEq)` and requires it to reach `Active`.
async fn apply_eq(core: &FakeCore, op: &str, revision: u64, curve: &str) {
    core.send(&CoreFrame::ConfigApply {
        device: "dot2-d".into(),
        core_node_id: "core-1".into(),
        data_epoch: 1,
        application_id: format!("app-{op}"),
        operation_id: op.into(),
        desired_revision: revision,
        block_generation: revision,
        block: ConfigBlock::AudioEq,
        schema_version: 1,
        block_hash: format!("hash-{op}"),
        expected_gateway_boot_id: None,
        expected_state_revision: None,
        capability_fingerprint: None,
        values: json!({ "curve": curve, "bands": bands() }),
    })
    .await;
    let receipt = core
        .until(
            |f| matches!(f, GatewayFrame::ConfigReceipt { operation_id, .. } if operation_id == op),
        )
        .await;
    let GatewayFrame::ConfigReceipt { status, .. } = receipt else {
        unreachable!("filtered on ConfigReceipt")
    };
    assert_eq!(
        status,
        ConfigReceiptStatus::Active,
        "{op} must reach Active"
    );
}

async fn flat_reference() -> Vec<i16> {
    let (core, probes) = boot_lx06(&state_dir("lx06eq-flat-ref"), false).await;
    let flat = play_and_capture(&core, &probes, "lx06eq-play-flat", &wav_48k(4096, 8000)).await;
    assert!(
        flat.len() >= 4000,
        "reference capture too short: {}",
        flat.len()
    );
    flat
}

/// `off -> custom -> off` inside one boot. The middle leg must not equal the
/// passthrough, and both ends must equal it bit for bit: a stale biquad or a
/// leftover gain after "off" would show up as a non-flat second end.
#[tokio::test]
async fn lx06_shared_playback_eq_toggles_off_custom_off_staying_bit_exact_at_both_ends() {
    let wav = wav_48k(4096, 8000);
    let flat = flat_reference().await;
    let (core, probes) = boot_lx06(&state_dir("lx06eq-toggle"), true).await;

    apply_eq(&core, "lx06eq-off-1", 1, "off").await;
    let first = play_and_capture(&core, &probes, "lx06eq-play-off-1", &wav).await;
    assert_eq!(
        first, flat,
        "off with preserved bands must pass PCM bit-identically"
    );

    apply_eq(&core, "lx06eq-custom", 2, "custom").await;
    let active = play_and_capture(&core, &probes, "lx06eq-play-custom", &wav).await;
    // The harness keeps non-zero samples only, and a filtered crossing can round
    // to zero, so the counts legitimately differ; what must not differ is the content.
    assert!(!active.is_empty(), "the custom leg produced no audio");
    assert_ne!(
        active, flat,
        "custom bands must actively process audio between the two passthroughs"
    );

    apply_eq(&core, "lx06eq-off-2", 3, "off").await;
    let second = play_and_capture(&core, &probes, "lx06eq-play-off-2", &wav).await;
    assert_eq!(
        second, flat,
        "switching back to off must restore bit-exact passthrough"
    );
}

/// A cold boot sends no ConfigApply: the persisted `audio_eq.json` alone must
/// put the saved ACTIVE bands back, sample-identical to the boot that set them.
#[tokio::test]
async fn lx06_shared_playback_eq_cold_boots_into_the_persisted_active_curve() {
    let wav = wav_48k(4096, 8000);
    let flat = flat_reference().await;
    let sd = state_dir("lx06eq-cold-active");

    let active = {
        let (core, probes) = boot_lx06(&sd, true).await;
        apply_eq(&core, "lx06eq-cold-set", 1, "custom").await;
        play_and_capture(&core, &probes, "lx06eq-cold-play-1", &wav).await
    };
    assert_ne!(active, flat, "the persisted curve must be an active one");

    let (core, probes) = boot_lx06(&sd, true).await;
    let cold = play_and_capture(&core, &probes, "lx06eq-cold-play-2", &wav).await;
    assert_eq!(
        cold, active,
        "cold boot must run the persisted bands, not fall back to passthrough"
    );
}
