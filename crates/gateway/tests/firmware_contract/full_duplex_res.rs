//! Full-duplex STFT-ERB Residual Echo Suppressor (RES) capture_thread contract:
//! - Everyday half-duplex emits `echo_gated: None` (RES idle / 0% CPU).
//! - Switching to `duplex_requested = "full"` activates RES in `capture_thread`,
//!   emitting `echo_gated: Some(false)` while idle and during verified-reference
//!   healthy active playback (`EchoPathHealth::Healthy`, `ref_locked`).
//! - Degrading/unlocking the hardware reference during active playback fails
//!   closed immediately to `echo_gated: Some(true)`.
//! - Switching back to `"half"` resets RES cleanly and restores `echo_gated: None`.

use crate::support::*;
use home_mate_device_gateway::firmware::FirmwareConfig;
use home_mate_device_gateway::protocol::{
    CoreFrame, EchoPathHealth, GatewayFrame, PROTOCOL_MIN_VERSION, PROTOCOL_VERSION,
};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn full_duplex_res_toggles_echo_gated_and_fails_closed_when_unverified() {
    let probes = Arc::new(Mutex::new(Probes::default()));
    let (mut hw, _btn) = FakeHardware::new(probes);
    hw.pace_playback = true;
    let ref_mode = hw.capture_reference_mode.clone();
    ref_mode.store(1, Ordering::Relaxed);
    hw.capture_pace_ms = 20;
    let (core, port) = spawn_fake_core().await;
    let cfg = FirmwareConfig {
        core_addr: format!("127.0.0.1:{port}"),
        state_dir: state_dir("full-duplex-res"),
        loudness: false,
        aec: true,
        ..Default::default()
    };
    spawn_firmware(cfg, Arc::new(hw));
    let _hello = core.recv().await;
    core.send(&CoreFrame::HelloAck {
        protocol: PROTOCOL_VERSION,
        min_protocol: PROTOCOL_MIN_VERSION,
        core_version: "test-core".into(),
        supported_versions: vec![],
        capabilities: vec![],
        generation: 1,
    })
    .await;

    core.send(&CoreFrame::MicSession {
        device: "dot2-d".into(),
        action: "start".into(),
        mode: None,
    })
    .await;

    // 1. Everyday half-duplex default: AudioChunk carries `echo_gated: None`.
    let chunk_half = core
        .until(|f| matches!(f, GatewayFrame::AudioChunk { .. }))
        .await;
    let GatewayFrame::AudioChunk { echo_gated, .. } = chunk_half else {
        unreachable!()
    };
    assert_eq!(echo_gated, None, "half-duplex must emit echo_gated=None");

    // 2. Negotiate full duplex: capture_thread enters RES mode and emits `Some(false)` idle.
    core.send(&CoreFrame::ModeSet {
        device: "dot2-d".into(),
        duplex_requested: "full".into(),
    })
    .await;
    let mode_full = core
        .until(|f| {
            matches!(
                f,
                GatewayFrame::ModeReport { duplex, .. } if duplex.effective == "full"
            )
        })
        .await;
    assert!(matches!(mode_full, GatewayFrame::ModeReport { .. }));
    let chunk_full_idle = core
        .until(|f| {
            matches!(
                f,
                GatewayFrame::AudioChunk {
                    echo_gated: Some(false),
                    ..
                }
            )
        })
        .await;
    assert!(matches!(
        chunk_full_idle,
        GatewayFrame::AudioChunk {
            echo_gated: Some(false),
            ..
        }
    ));

    // 3. Verified-reference active playback (`capture_reference_mode = 1`):
    //    real fake-DAC playback locks dealias -> EchoPathHealth::Healthy ("ref_locked").
    //    RES handles echo in frequency domain so AudioChunk streams continuously with
    //    `echo_gated: Some(false)` throughout healthy playback.
    ref_mode.store(1, Ordering::Relaxed);
    let mut rng = 7u64;
    let mut pcm = Vec::with_capacity(48_000 * 6 * 2);
    for _ in 0..48_000 * 6 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let sample = ((rng >> 33) as i32 % 6000 - 3000) as i16;
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    let mut wav = wav_48k(pcm.len() / 2, 1);
    wav[44..].copy_from_slice(&pcm);
    core.send(&play_frame("res-live-1", &wav, Some("voice")))
        .await;
    let _ = core
        .until(|f| {
            matches!(
                f,
                GatewayFrame::EchoHealth {
                    health: EchoPathHealth::Healthy,
                    reason,
                    ..
                } if reason == "ref_locked"
            )
        })
        .await;
    let chunk_healthy_playing = core
        .until(|f| {
            matches!(
                f,
                GatewayFrame::AudioChunk {
                    echo_gated: Some(false),
                    ..
                }
            )
        })
        .await;
    assert!(matches!(
        chunk_healthy_playing,
        GatewayFrame::AudioChunk {
            echo_gated: Some(false),
            ..
        }
    ));

    // 4. Degrade hardware reference during live playback (`capture_reference_mode = 2`):
    //    dealias loses lock -> capture_thread must fail closed with `echo_gated: Some(true)`.
    ref_mode.store(2, Ordering::Relaxed);
    let chunk_degraded = core
        .until(|f| {
            matches!(
                f,
                GatewayFrame::AudioChunk {
                    echo_gated: Some(true),
                    ..
                }
            )
        })
        .await;
    assert!(matches!(
        chunk_degraded,
        GatewayFrame::AudioChunk {
            echo_gated: Some(true),
            ..
        }
    ));

    // 5. Stop playback and revert to half duplex: RES resets and `echo_gated` returns to `None`.
    core.send(&CoreFrame::Stop {
        task_id: "res-live-1".into(),
        flush: true,
    })
    .await;
    core.send(&CoreFrame::ModeSet {
        device: "dot2-d".into(),
        duplex_requested: "half".into(),
    })
    .await;
    let _ = core
        .until(|f| {
            matches!(
                f,
                GatewayFrame::ModeReport { duplex, .. } if duplex.effective == "half"
            )
        })
        .await;
    let chunk_reverted = core
        .until(|f| {
            matches!(
                f,
                GatewayFrame::AudioChunk {
                    echo_gated: None,
                    ..
                }
            )
        })
        .await;
    assert!(matches!(
        chunk_reverted,
        GatewayFrame::AudioChunk {
            echo_gated: None,
            ..
        }
    ));
}
