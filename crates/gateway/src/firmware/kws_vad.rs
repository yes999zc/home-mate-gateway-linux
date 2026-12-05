//! G2 sidecar-VAD block-alignment ledger for the `hm-kws` sidecar.
//!
//! The sidecar classifies every 80 ms block it consumes but reports only
//! EDGES, asynchronously, on stdout. The flag the capture thread attaches to
//! an `audio_chunk` must therefore be anchored by the capture thread itself,
//! not raced out of the stdout reader:
//!
//! - every store packs `(generation << 2) | state` in one `AtomicU64`;
//! - the generation is bumped at every sidecar lifecycle discontinuity
//!   (spawn attempt, exit, error, reader end), monotonically across
//!   respawns;
//! - the capture thread LATCHES the decision once per uplink block at a
//!   fixed point BEFORE the block is fed (`KwsFeed::latch_vad`), so chunk N
//!   deterministically carries the causal decision for blocks <= N-1 — the
//!   same acoustic edge can no longer land on different chunks depending on
//!   microsecond timing between the feed and the old send-time read;
//! - when a latch sees a generation change since the previous block, the
//!   chunk carries `None` for that block (the core's documented fallback)
//!   instead of a decision formed from another PCM history.

use std::sync::atomic::{AtomicU64, Ordering};

/// Lock-free tri-state for sidecar neural VAD (`0 = None/unknown`,
/// `1 = Some(false)`, `2 = Some(true)`). Reset to `None` whenever the sidecar
/// exits or restarts so `hm-core` seamlessly falls back to local/energy VAD.
pub(super) const VAD_UNKNOWN: u8 = 0;
pub(super) const VAD_SILENCE: u8 = 1;
pub(super) const VAD_SPEECH: u8 = 2;

const VAD_GEN_SHIFT: u32 = 2;

pub(super) fn decode_vad_state(raw: u8) -> Option<bool> {
    match raw {
        VAD_SILENCE => Some(false),
        VAD_SPEECH => Some(true),
        _ => None,
    }
}

pub(super) fn pack_vad_decision(gen: u64, state: u8) -> u64 {
    debug_assert!(state <= VAD_SPEECH);
    (gen << VAD_GEN_SHIFT) | u64::from(state)
}

pub(super) fn unpack_vad_decision(packed: u64) -> (u64, u8) {
    // The state field is the low two bits (`0b11`), not a single-bit mask.
    (packed >> VAD_GEN_SHIFT, (packed & 0b11) as u8)
}

/// Store one VAD state, optionally bumping the generation. A CAS loop keeps
/// the store monotonic: a previous-generation reader thread that stores its
/// final `unknown` while dying must never overwrite a newer generation's
/// decision.
pub(super) fn store_vad_decision(target: &AtomicU64, bump_gen: bool, state: u8) {
    loop {
        let cur = target.load(Ordering::Acquire);
        let (cur_gen, _) = unpack_vad_decision(cur);
        let gen = if bump_gen { cur_gen + 1 } else { cur_gen };
        let next = pack_vad_decision(gen, state);
        if target
            .compare_exchange(cur, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return;
        }
    }
}

/// The per-block association rule behind `KwsFeed::latch_vad`, free so the
/// regression tests can drive it directly against synthetic store
/// sequences.
pub(super) fn latch_vad_decision(packed: u64, last_gen: &mut Option<u64>) -> Option<bool> {
    let (gen, state) = unpack_vad_decision(packed);
    if state == VAD_UNKNOWN || *last_gen != Some(gen) {
        *last_gen = Some(gen);
        return None;
    }
    decode_vad_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One capture window of the G2 latch contract: `packed` is the sidecar
    /// decision state visible at the capture thread's fixed pre-feed latch
    /// point, `last_gen` is the thread's continuity memory.
    fn latch(packed: u64, last_gen: &mut Option<u64>) -> Option<bool> {
        latch_vad_decision(packed, last_gen)
    }

    /// G2 regression: the silence→speech edge the sidecar measured on block
    /// 4 must produce exactly ONE false→true edge across the chunk stream
    /// for every stdout delivery depth (the sidecar queue is up to 8 blocks
    /// deep), and never on a chunk before the first one that can causally
    /// know about it. The old send-time read put the same edge on different
    /// chunks depending on microsecond timing between the feed and the read
    /// — dropped/duplicated edges at the core.
    #[test]
    fn the_vad_edge_lands_on_exactly_one_chunk_for_every_delivery_depth() {
        const EDGE_BLOCK: u64 = 4;
        const BLOCKS: u64 = 9;
        for depth in 1..=4usize {
            let decision = AtomicU64::new(pack_vad_decision(0, VAD_UNKNOWN));
            let mut last_gen: Option<u64> = None;
            let mut flags: Vec<Option<bool>> = Vec::new();
            for block in 1..=BLOCKS {
                // The driver prints `vad:false` after its first block; a
                // deeper backlog delays every line by the same amount.
                if block == 2 {
                    store_vad_decision(&decision, true, VAD_SILENCE);
                }
                // The stdout line for the edge block becomes visible before
                // the latch of block `EDGE_BLOCK + depth`.
                if block == EDGE_BLOCK + depth as u64 {
                    store_vad_decision(&decision, false, VAD_SPEECH);
                }
                flags.push(latch(decision.load(Ordering::Acquire), &mut last_gen));
            }
            let edges: Vec<usize> = flags
                .iter()
                .enumerate()
                .filter(|(i, f)| **f == Some(true) && (i == &0 || flags[i - 1] != Some(true)))
                .map(|(i, _)| i)
                .collect();
            assert_eq!(
                edges.len(),
                1,
                "depth {depth}: exactly one speech edge expected: {flags:?}"
            );
            // Chunk N carries the causal decision for blocks <= N-1, so the
            // edge measured on block 4 (chunk index 3) first appears on
            // chunk 4 + depth.
            assert_eq!(
                edges[0] as u64 + 1,
                EDGE_BLOCK + depth as u64,
                "depth {depth}: edge landed on the wrong chunk: {flags:?}"
            );
            // Causality: the onset block's own chunk must not already claim
            // speech — its flag was fixed before the block was even fed.
            assert_eq!(
                flags[3],
                Some(false),
                "depth {depth}: non-causal early edge: {flags:?}"
            );
            // No flicker: once speech is reported it holds (the driver only
            // emits edges, and the latch is monotone within one generation).
            let first_true = edges[0];
            assert!(
                flags[first_true..].iter().all(|f| *f == Some(true)),
                "depth {depth}: speech state flickered: {flags:?}"
            );
        }
    }

    /// G2 regression, the old defect stated directly: with an empty sidecar
    /// queue the driver consumes block N and prints the edge line
    /// microseconds after the capture thread's feed, INSIDE block N's
    /// window. The old send-time read (`vad_speech()` after
    /// `publish_before_kws`) then attached the edge to chunk N itself — a
    /// decision about PCM that had already gone out — while the same edge
    /// under a one-block backlog landed on chunk N+1. The pre-feed latch
    /// fixes chunk N's flag before the feed, so the race window no longer
    /// exists.
    #[test]
    fn an_edge_raced_into_the_feed_window_cannot_land_on_its_own_block() {
        const ONSET_BLOCK: usize = 4; // chunk index 3
        let decision = AtomicU64::new(pack_vad_decision(0, VAD_UNKNOWN));
        let mut latch_gen: Option<u64> = None;
        let mut chunk_flags: Vec<Option<bool>> = Vec::new();
        // Blocks 1-3: the driver's initial `vad:false` arrives after its
        // first consumed block (spawn bump + first verdict), then silence
        // holds.
        for block in 1..=ONSET_BLOCK {
            if block == 2 {
                store_vad_decision(&decision, true, VAD_SILENCE);
            }
            chunk_flags.push(latch(decision.load(Ordering::Acquire), &mut latch_gen));
        }
        assert_eq!(
            chunk_flags[3],
            Some(false),
            "the latch fixed chunk 4's flag BEFORE its feed: {chunk_flags:?}"
        );
        // NOW the sidecar consumes block 4 and the edge line arrives inside
        // block 4's window (the old code would read it here, at send time).
        store_vad_decision(&decision, false, VAD_SPEECH);
        let send_time_read =
            decode_vad_state(unpack_vad_decision(decision.load(Ordering::Acquire)).1);
        assert_eq!(
            send_time_read,
            Some(true),
            "the old send-time read claims speech on the onset block itself"
        );
        // The latched chunk 4 flag is untouched: the edge belongs to chunk 5.
        assert_eq!(
            chunk_flags[3],
            Some(false),
            "chunk 4 must stay causal after the race"
        );
        let mut after = chunk_flags.clone();
        after.push(latch(decision.load(Ordering::Acquire), &mut latch_gen));
        assert_eq!(
            after[ONSET_BLOCK],
            Some(true),
            "the edge lands on the chunk after the onset block: {after:?}"
        );
    }

    /// G2 regression: every sidecar lifecycle discontinuity (exit/error/
    /// reader end + respawn attempt) bumps the generation, and the first
    /// latch past a bump carries `None` for that block — the core falls back
    /// for exactly the boundary block instead of stitching a decision formed
    /// from the previous sidecar's PCM history across the restart. The raw
    /// tri-state had no such boundary: a stale `speech` state survived until
    /// a new edge line arrived.
    #[test]
    fn a_sidecar_restart_marks_one_unknown_boundary_block_without_stale_speech() {
        let decision = AtomicU64::new(pack_vad_decision(0, VAD_UNKNOWN));
        let mut last_gen: Option<u64> = None;
        let mut flags: Vec<Option<bool>> = Vec::new();
        // Spawn attempt bumps to gen 1; the first verdict is speech.
        store_vad_decision(&decision, true, VAD_SPEECH);
        flags.push(latch(decision.load(Ordering::Acquire), &mut last_gen));
        flags.push(latch(decision.load(Ordering::Acquire), &mut last_gen));
        assert_eq!(
            flags,
            [None, Some(true)],
            "first decision after a spawn is a boundary; then speech holds"
        );
        // The sidecar exits (reader end) and a respawn attempt bumps again.
        // Both land inside ONE block window here: one latch observes it.
        store_vad_decision(&decision, true, VAD_UNKNOWN);
        store_vad_decision(&decision, true, VAD_UNKNOWN);
        flags.push(latch(decision.load(Ordering::Acquire), &mut last_gen));
        assert_eq!(
            flags.last(),
            Some(&None),
            "the restart boundary block must carry None: {flags:?}"
        );
        // The respawned detector's first verdict (echo tail after the
        // restart) is speech: it is the NEW detector's own belief, formed
        // from post-restart blocks, so it is carried from the first latch
        // that sees it — the pre-restart speech never crossed the boundary.
        store_vad_decision(&decision, false, VAD_SPEECH);
        flags.push(latch(decision.load(Ordering::Acquire), &mut last_gen));
        flags.push(latch(decision.load(Ordering::Acquire), &mut last_gen));
        assert_eq!(
            flags,
            [None, Some(true), None, Some(true), Some(true)],
            "no stale pre-restart state may cross the boundary: {flags:?}"
        );
    }

    /// The generation inside the packed decision must never move backwards:
    /// stores interleave between the supervisor thread (spawn/reap) and the
    /// stdout reader (edges, exit, error), and a dying reader's final store
    /// must not erase a newer sidecar's decision.
    #[test]
    fn vad_stores_never_move_the_generation_backwards() {
        let decision = AtomicU64::new(pack_vad_decision(0, VAD_UNKNOWN));
        store_vad_decision(&decision, false, VAD_SILENCE);
        assert_eq!(
            unpack_vad_decision(decision.load(Ordering::Acquire)),
            (0, VAD_SILENCE)
        );
        store_vad_decision(&decision, true, VAD_SPEECH);
        assert_eq!(
            unpack_vad_decision(decision.load(Ordering::Acquire)),
            (1, VAD_SPEECH)
        );
        store_vad_decision(&decision, true, VAD_UNKNOWN);
        assert_eq!(
            unpack_vad_decision(decision.load(Ordering::Acquire)),
            (2, VAD_UNKNOWN)
        );
        // New detector's first edge keeps the current generation.
        store_vad_decision(&decision, false, VAD_SPEECH);
        assert_eq!(
            unpack_vad_decision(decision.load(Ordering::Acquire)),
            (2, VAD_SPEECH)
        );
    }
}
