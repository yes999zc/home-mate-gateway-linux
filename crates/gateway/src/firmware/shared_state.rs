//! Cross-thread firmware state: the mutex-protected `Shared` the thread
//! fleet converges on, the poison-aware lock helper, the watchdog
//! playback-progress heartbeat, and the unrecoverable audio-fact latch.
//!
//! G2 split (2026-12-05): `role.rs` was at the recorded 1,500-line gate with
//! this PR needing a `Shared` field, so this cohesive block moved here
//! VERBATIM (`role.rs` re-exports every name, so no import path changed).
//! No behaviour change; the media-duck field lands with the G2 duck commit.

use super::*;

/// Poison-aware mutex lock: if a thread panicked while holding the lock,
/// record an `AudioFault` so the supervisor restarts cleanly (code 75) and
/// recover the inner guard instead of cascading panics.
pub(super) fn lock_or_fault<'a, T>(
    m: &'a Mutex<T>,
    fault: Option<&AudioFault>,
    label: &str,
) -> std::sync::MutexGuard<'a, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => {
            if let Some(f) = fault {
                f.request(format!("mutex poisoned: {label}"));
            }
            poisoned.into_inner()
        }
    }
}

pub(super) type LedFadeState = ([(u8, u8, u8); leds::RING_LEDS], tokio::time::Instant);

pub(super) struct Shared {
    #[cfg(feature = "board-lx06")]
    pub(super) vendor: Option<Arc<lx06_vendor::VendorMonitor>>,
    #[cfg(feature = "board-lx06")]
    pub(super) keyword_link: Option<u64>,
    pub(super) mute_revision: u64,
    #[cfg(feature = "board-lx06")]
    pub(super) last_reported_mute: Option<bool>,
    /// Outbound north writer for the live connection (None between links).
    pub(super) north_tx: Option<NorthTx>,
    pub(super) mic_on: bool,
    pub(super) volume: u64,
    /// Device-owned hardware mic mute (privacy): gates uplink, forces the
    /// muted LED, persists across reboots (onepager §3-3).
    pub(super) muted: bool,
    /// Last AssistantState (repainted after reconnects).
    pub(super) led_state: Option<String>,
    /// LED B: green→black fade on window close (from-frame, started-at). The
    /// animation tick owns it; paint_led defers to it instead of painting the
    /// new state immediately.
    pub(super) led_fade: Option<LedFadeState>,
    /// Volume-arc suppression window (EchoMuse mechanism, stage C UX):
    /// while set, state frames are RECORDED into led_state but not painted;
    /// expiry repaints the latest recorded state (mute-aware). None = no arc.
    pub(super) arc_until: Option<tokio::time::Instant>,
    /// The level the live arc draws (v1 mechanism #12: the arc must survive
    /// any re-render, not only the instant the key was pressed).
    pub(super) arc_level: u64,
    /// v1 mechanism (#12): the machine-health lamp. `Reboot` until the first
    /// handshake verdict; `Protocol` sticks until a FULL handshake succeeds;
    /// `Offline` tracks the link. NEVER set from AssistantState — these are
    /// gateway-local facts, and the lamp outranks every semantic state except
    /// the mute latch.
    pub(super) link_fault: Option<leds::HealthLamp>,
    /// Wi-Fi probe verdict (v1 mechanism #12): true only after the debounced
    /// probe saw the interface unassociated twice in a row. A failed or
    /// timed-out probe leaves this value alone (three-state honesty: the
    /// probe never claims "down" it cannot prove).
    pub(super) wifi_down: bool,
    /// Local Wi-Fi provisioning notice state (#23): entered on mute hold,
    /// stops playback, rejects new Play/PlayBegin, lights provisioning lamp,
    /// and NEVER triggers factory reset.
    pub(super) wifi_provisioning: bool,
    /// Monotonic deadline (`kws::mono_ms()`) when local Wi-Fi provisioning
    /// expires and falls back to normal operation (#23).
    pub(super) wifi_provisioning_until_ms: Option<u64>,
    /// Night-mode brightness schedule (#35).
    pub(super) night_mode: leds::NightMode,
    /// LED ring physical orientation (#35).
    pub(super) led_orientation: leds::LedOrientation,
    pub(super) duplex_requested: String,
    /// What the link actually runs. Boot default is always `"half"`.
    /// On both `board-dot2` and `board-lx06` with hardware-reference AEC enabled,
    /// the gateway supports `"full"` duplex negotiation (used by on-demand S2S
    /// realtime chat mode); non-AEC builds stay `"half"`.
    pub(super) duplex_effective: String,
    /// Explicit opt-in gate for legacy acoustic `bargein.rs` local ALSA flush.
    /// Defaults to `false` so S2S full-duplex interruption is driven cleanly by
    /// the realtime S2S model + loopback Core `Stop` (~42 ms) without energy/corr
    /// self-stop races.
    pub(super) local_barge_stop_enabled: bool,
    /// Active play per channel: (task_id, expected_ms).
    pub(super) active: [Option<(String, u64)>; 2],
    /// 48k samples actually written to the DAC per channel (voice=0,
    /// music=1) — the played-side term of the v0.3 stream overflow budget.
    pub(super) played: [u64; 2],
    /// Loopback probe (task B): bumped when a playback stream starts, so the
    /// capture-side track restarts at the same moment the DAC-side track
    /// does (both files must describe the same window).
    pub(super) play_epoch: u64,
    /// 2026-11-14 (M6c-2): the output tone requested by the core. The
    /// playback thread rebuilds its stage when `eq_rev` changes (one lock per
    /// period, same pattern as `volume`), so a console save is heard on the
    /// next 42.7 ms period without a restart.
    pub(super) eq_curve: Option<loudness::Curve>,
    pub(super) eq_bands: Vec<loudness::CustomBand>,
    pub(super) eq_rev: u64,
    /// Channel-live truth from the playback thread ([voice, music]) — the
    /// writer's view of "audio is being written", updated on every
    /// transition. The barge-in detector arms on voice, the keyword guard
    /// needs "any playback" (D/T5).
    pub(super) play_live: [bool; 2],
    /// Keyword spotter status (D/T4): present when the sidecar was enabled.
    /// Replayed on reconnect so a false "running" is impossible.
    pub(super) kws_status: Option<kws::SharedStatus>,
    /// R1j/P1: deploy handle (restart the spotter after writing kw.txt).
    pub(super) kws_control: Option<kws::KwsControl>,
    /// AEC mic fact replayed on every reconnect; built once at boot.
    pub(super) aec_detail: String,
    /// Shared acoustic correlation source, also retained for KWS when
    /// semantic barge-in is disabled. None without AEC or both consumers.
    pub(super) barge: Option<Arc<std::sync::Mutex<bargein::Detector>>>,
    /// Task id a pending flush is answering (R0, 2026-11-13): a stop defers
    /// its receipt until FlushDone, and that receipt belongs to exactly this
    /// task — never to whatever play took the channel slot meanwhile.
    pub(super) pending_stop: [Option<String>; 2],
    /// R1d local stop: the capture thread's near-end reflex already flushed
    /// the voice channel. (task_id, fired_ms) lives here until FlushDone
    /// reports the hardware fact north, so the frame names the play that was
    /// actually cut. While set, further chunks for that task are dropped: the
    /// core is still synthesizing and would otherwise re-open the channel it
    /// just lost (a 3 s fact latency cannot deliver its Stop in time).
    pub(super) local_stop: Option<(String, u64)>,
    /// Contract v2 §2.5 (#5, 2026-11-16): a retreat word the spotter heard
    /// and this device is acting on NOW. One episode at a time; the audio is
    /// cut locally (both channels) and the fact is reported north when the
    /// hardware flush completes. This is NOT a second session state machine —
    /// the core's close_session remains the only authority.
    pub(super) local_exit: Option<LocalExit>,
    /// Sender into the playback thread for the local reflex. Set once the
    /// channel exists; the capture thread must not own a second one.
    pub(super) play_tx: Option<std::sync::mpsc::Sender<PlayCmd>>,
    /// v0.2.9 (wake arbitration): the loudest post-AEC block of the last
    /// `LEVEL_WINDOW_BLOCKS`, in dBFS. Written by the capture thread on every
    /// block, read when the spotter reports a hit — which happens up to
    /// `lag_ms` later. A window PEAK rather than the instantaneous level: by
    /// the time the model fires, the phrase may already be over.
    pub(super) mic_level: LevelWindow,
    /// Issue #13 RC-4: sliding window of `post_db - ref_db` (dB) during locked
    /// active playback so retreat words can confirm near-end dominance over TTS.
    pub(super) post_ref_margin: LevelWindow,
    /// Per-channel generation bumped on every Play/PlayBegin/Stop/teardown so
    /// an in-flight decode in the decode worker drops its stale output.
    pub(super) decode_gen: [u64; 2],
    /// Connection generation bumped on every north_connect_and_serve session.
    pub(super) link_gen: u64,
    /// Negotiated protocol version and `config_apply_v2` capability for the
    /// active north link.
    pub(super) negotiated_protocol: u32,
    pub(super) config_apply_v2: bool,
    pub(super) gateway_boot_id: String,
    pub(super) led_tz_offset_minutes: i16,
    pub(super) led_timezone: Option<String>,
    pub(super) volume_cap: f64,
    pub(super) mix_gain: f32,
    pub(super) vad_threshold: f32,
    /// G2 media-only duck: the CONFIGURED depth as a linear gain
    /// (acoustics `media_duck_db`, 0 > db >= -60). `None` = the duck is not
    /// configured and the playback mixer never changes the media path; the
    /// per-period ARM decision is the local voice-over-media overlap policy
    /// in `playback_thread` (explicit core-side arming lands with the C3
    /// media-period slice). Voice samples are never multiplied by this.
    pub(super) media_duck_gain: Option<f32>,
    pub(super) config_journal: config_journal::ConfigJournal,
    pub(super) pending_eq_receipt: Option<PendingEqConfig>,
    pub(super) pending_kws_receipt: Option<north_config::PendingKwsConfig>,
}

#[derive(Debug, Clone)]
pub(super) struct PendingEqConfig {
    pub(super) eq_rev: u64,
    pub(super) receipt: config_journal::ConfigReceiptData,
    pub(super) persisted_values: serde_json::Value,
}

impl Shared {
    pub(super) fn stamp(&self, chan: Chan) -> PlayStamp {
        PlayStamp {
            link: self.link_gen,
            channel: self.decode_gen[if chan == Chan::Voice { 0 } else { 1 }],
        }
    }
    pub(super) fn send_play(&self, tx: &std::sync::mpsc::Sender<PlayCmd>, action: PlayAction) {
        let stamp = self.stamp(action.chan());
        let _ = tx.send(PlayCmd { stamp, action });
    }

    pub(super) fn chan_slot(&mut self, chan: Chan) -> &mut Option<(String, u64)> {
        &mut self.active[if chan == Chan::Voice { 0 } else { 1 }]
    }
}

/// Playback-progress heartbeat for the watchdog (2026-11-13).
///
/// The 2026-11-13 hang: the device stopped writing to the DAC while the
/// process stayed up. Nothing in the firmware noticed, so the core waited for
/// a `play_finished` that could never come. The playback thread publishes
/// "this write is outstanding, for THIS live set" and the async pump compares
/// the age. A starve (live stream, no complete period yet, waiting for the
/// next chunk) is deliberately NOT a stall: an outstanding write that cannot
/// complete is the only trip.
#[derive(Default)]
pub(crate) struct PlayProgress {
    /// Which channels were live when the OUTSTANDING write began (0 = the
    /// idle silence clock), recorded at the write site.
    write_mask: std::sync::atomic::AtomicU8,
    want_write: std::sync::atomic::AtomicBool,
    at_ms: std::sync::atomic::AtomicU64,
}

impl PlayProgress {
    /// Called immediately before EVERY DAC write (data period or silence
    /// clock), carrying the live set computed at the write site. Stamping
    /// here (not only on completion) is what makes a blocked ioctl visible:
    /// the stamp ages while the thread cannot advance it.
    pub(super) fn begin_write(&self, live: u8) {
        use std::sync::atomic::Ordering::{Relaxed, Release};
        self.write_mask.store(live, Relaxed);
        self.at_ms.store(kws::mono_ms(), Relaxed);
        self.want_write.store(true, Release);
    }

    pub(super) fn end_write(&self) {
        use std::sync::atomic::Ordering::{Relaxed, Release};
        self.at_ms.store(kws::mono_ms(), Relaxed);
        self.want_write.store(false, Release);
    }

    pub(super) fn clear(&self) {
        use std::sync::atomic::Ordering::{Relaxed, Release};
        self.want_write.store(false, Release);
        self.write_mask.store(0, Relaxed);
    }

    /// Channels blocked by a write that has not completed within `bound_ms`
    /// (0 = watchdog off). `Some(0)` means the DAC is wedged while nothing
    /// was live (the silence clock itself): no receipt is owed, but audio can
    /// never come back without a restart. `None` = healthy, including a plain
    /// starve (no outstanding write at all).
    pub(super) fn stalled(&self, now: u64, bound_ms: u64) -> Option<u8> {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        if bound_ms == 0 || !self.want_write.load(Acquire) {
            return None;
        }
        if now.saturating_sub(self.at_ms.load(Relaxed)) >= bound_ms {
            Some(self.write_mask.load(Relaxed))
        } else {
            None
        }
    }
}

/// An unrecoverable audio fault (2026-11-13, M4).
///
/// The owed `failed` receipts go north, but the process cannot heal a wedged
/// DAC: the only recovery is a fresh codec bring-up, so the firmware exits
/// nonzero inside a bounded window and the supervisor starts it again. If the
/// kernel will not release the blocked write (D state), the process cannot
/// leave at all — that is an IMAGE-level fault and the supervisor cannot save
/// it; the contract says so instead of claiming coverage.
#[derive(Default)]
pub(super) struct AudioFault {
    reason: Mutex<Option<String>>,
    notify: tokio::sync::Notify,
}

impl AudioFault {
    /// First request wins: a second wedged channel must not overwrite the
    /// first reason (both channels fail through the same write gate).
    pub(super) fn request(&self, reason: String) -> bool {
        let mut slot = self.reason.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return false;
        }
        *slot = Some(reason);
        drop(slot);
        self.notify.notify_one();
        true
    }

    pub(super) fn take(&self) -> Option<String> {
        self.reason.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub(super) fn is_requested(&self) -> bool {
        self.reason
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(super) async fn notified(&self) {
        self.notify.notified().await;
    }
}

/// Exit code for an unrecoverable audio fault (sysexits EX_TEMPFAIL — the
/// supervisor restart is exactly the remedy). 0 stays reserved for an
/// intentional TERM; any nonzero exit is already "failure" to the supervisor.
pub const AUDIO_FAULT_EXIT_CODE: i32 = 75;

/// Bounded drain before the fault exit. The runtime is single-threaded, so
/// this MUST be an async sleep: the north writer needs the scheduler to put
/// the owed `failed` receipts on the socket first.
pub(super) const AUDIO_FAULT_DRAIN_MS: u64 = 1_500;
