#!/system/bin/sh
# hm-kws launcher (D/T4).
#
# emOS has no /lib/ld-linux-aarch64.so.1, so the glibc-built driver runs under
# the bundled Debian loader (the KWS spike proved this path on 2026-11-10).
# Everything resolves next to this script; the firmware spawns it with KWS_CPU
# (default cpu3) and feeds raw s16le 16 kHz mono blocks on stdin.
#
# Sensitivity (2026-11-15, user report: dot2-e false-woke three times in 15 min
# while a TV talked). RUI's production point was --threshold 0.07 --score 4.0,
# which is maximally permissive (it was tuned for a 2-syllable wake word on a
# different model). sherpa-onnx's own defaults are 0.25/1.0; this bundle runs
# 0.25/3.0 — the standard operating point — and both are env-overridable so a
# node can be re-tuned from the firmware without a new bundle:
#   KWS_THRESHOLD=0.18 KWS_SCORE=3.5 -> more recall, more false wakes
# The ASR wake fallback stays on, so a stricter spotter cannot make a node
# deaf: the word still wakes through the transcript (~1 s slower).
#
# `--name` is only the label the driver puts in its `ready`/`hit` events. It is
# read from the node's identity file instead of being baked in here, so this
# script is IDENTICAL on every node and can ship inside a signed release
# (2026-11-15: the seed used to patch `--name dot2-d` per device, which made the
# bundle node-specific and therefore unshippable as a component).
cd /data/local/tmp/hm-kws || exit 1
name=unknown
if [ -f /data/local/tmp/hm-direct/device-id ]; then
    name=$(cat /data/local/tmp/hm-direct/device-id)
fi
set -- \
  --tokens model/tokens.txt \
  --encoder model/encoder-epoch-13-avg-2-chunk-16-left-64.int8.onnx \
  --decoder model/decoder-epoch-13-avg-2-chunk-16-left-64.onnx \
  --joiner model/joiner-epoch-13-avg-2-chunk-16-left-64.int8.onnx \
  --keywords-file kw.txt \
  --threshold "${KWS_THRESHOLD:-0.25}" --score "${KWS_SCORE:-3.0}" --trailing-blanks 0 \
  --l2-threshold "${KWS_L2_THRESHOLD:-0.0}" --l2-score "${KWS_L2_SCORE:-2.20}" \
  --min-wake-ms "${KWS_MIN_WAKE_MS:-400}" --max-wake-ms "${KWS_MAX_WAKE_MS:-1400}" \
  --max-token-gap-ms "${KWS_MAX_TOKEN_GAP_MS:-380}" --l2-min-tokens "${KWS_L2_MIN_TOKENS:-7}" \
  --cpu "${KWS_CPU:-3}" --name "$name"
# Dot2 runs Silero VAD inside hm-core (in-process tract-onnx). Only attach sidecar
# Silero VAD when KWS_VAD_MODEL is explicitly set (and != "off") to an existing file.
if [ -n "${KWS_VAD_MODEL:-}" ] && [ "${KWS_VAD_MODEL}" != "off" ] && [ -f "$KWS_VAD_MODEL" ]; then
    set -- "$@" --vad-model "$KWS_VAD_MODEL"
fi
# Input gain is the driver's own default (1.0 = bit-exact passthrough) unless an
# operator sets HM_KWS_GAIN. The flag is not passed by default: an hm-kws built
# before --kws-gain rejects unknown options with exit 2 and the supervisor would
# restart-loop. When the flag is wanted, ask the driver first: --version prints
# its caps, a pre-capability driver prints nothing and exits 2.
if [ -n "${HM_KWS_GAIN:-}" ] && [ "${HM_KWS_GAIN}" != "1" ] && [ "${HM_KWS_GAIN}" != "1.0" ]; then
    caps=$(./ld-linux-aarch64.so.1 --library-path . ./hm-kws --version 2>/dev/null) || caps=
    case "$caps" in
        *kws-gain*) set -- "$@" --kws-gain "$HM_KWS_GAIN" ;;
        *) echo "[kws] run.sh: HM_KWS_GAIN=$HM_KWS_GAIN ignored - hm-kws has no --kws-gain (caps='$caps')" >&2 ;;
    esac
fi
# Parent watchdog (2026-12-05 orphan leak): if the gateway that spawned us
# dies without stopping us (SIGKILL to our pid only, panic, or a test
# harness abandoning the firmware), the gateway's stdin pipe does close and
# a healthy hm-kws exits on that EOF (driver.c: exit 0 = stdin EOF) - but a
# launcher script that never reads stdin (the test-fixture leak shape: six
# `/bin/sh .../kws/run.sh` orphans reparented to pid 1, killed on the dev
# machine on 2026-12-05 morning) and a driver wedged so it no longer acts on
# EOF (the 2026-11-14 muted-device `read()` class) will not self-terminate,
# and nobody would ever SIGNAL this process. This background watcher
# captures the ORIGINAL parent pid ($PPID at start; reparenting never
# changes the captured number) and kills the driver once `kill -0` stops
# seeing it. The fork survives the exec below (a separate process), and it
# releases stdin/stdout/stderr first so it never holds the gateway's pipes
# open past the driver's own lifetime (the supervisor joins its reader
# thread on stdout EOF). Guards:
#   * the watcher exits as soon as the driver itself is gone, so a normal
#     sidecar restart (deploy reload) never accumulates stray watchers;
#   * it snapshots the parent's process name and treats the parent as dead
#     when a RECYCLED pid now runs something else. The name comes from
#     /proc/<pid>/comm on the devices (always present; BusyBox ps supports
#     -o but rejects -p, so `ps -o comm= -p PID` is unusable there), from
#     ps on hosts without /proc (macOS), and the guard is skipped entirely
#     when neither can answer;
#   * a zombie parent still answers `kill -0`, so state Z - read from
#     /proc/stat on Linux, from `ps -o stat=` where /proc is absent (macOS)
#     - is treated as dead too (audit finding, 2026-12-05).
# INVARIANT: watchdog failure can never prevent driver start. POSIX (XCU
# 2.5.3) mandates PPID and BusyBox ash/mksh/dash all set it, so the :- guard
# is defense-in-depth; if PPID were somehow unset it is re-derived from
# /proc/$$/stat (field 4 = ppid; the greedy match to the LAST ')' is always
# comm's closer even when comm itself holds parens), a non-numeric or zero
# PPID disables the watcher (kill -0 0 would test the whole process group),
# and if all of that yields nothing the watchdog is skipped and the driver
# is exec'd directly.
# HM_KWS_WATCHDOG_TICK / HM_KWS_WATCHDOG_GRACE / HM_KWS_WATCHDOG_FIRST_TICK
# override the steady-state poll interval, the SIGTERM->SIGKILL grace and
# the one short first poll for tests; defaults 5s / 2s / 1s, validated as
# whole numbers >= 1 (grace >= 0) with the default substituted otherwise,
# so TICK=abc or TICK=0 cannot crash or hot-spin the watcher. The grace is
# polled at 1 s steps: the escalation still honors the full grace, but the
# wait ends within ~1 s of the driver's actual death instead of always
# sleeping it out. Contract-tested by tools/kws_watchdog_test.sh. The block
# between the BEGIN/END markers below must be mirrored byte-for-byte in
# deploy/lx06/kws-run.sh - both the contract test and the Rust fixture
# harness (support::kws_fixture_run_sh_preamble, which extracts the block
# verbatim) fail if the copies diverge.
# hm-kws parent watchdog: BEGIN - canonical block, byte-identical in both
# launchers; tools/kws_watchdog_test.sh diffs the two copies and the Rust
# fixture harness (support::kws_fixture_run_sh_preamble) extracts this
# block verbatim for the fake run.sh launchers.
hm_kws_comm_of() {
    # $1 = pid; print the process name, or nothing when it cannot be read.
    # /proc/<pid>/comm first (always present on the devices; BusyBox ps
    # supports -o but rejects -p, so `ps -o comm= -p PID` is unusable
    # there), ps only on hosts without /proc (macOS).
    if [ -r "/proc/$1/comm" ]; then
        cat "/proc/$1/comm" 2>/dev/null || true
    else
        ps -o comm= -p "$1" 2>/dev/null || true
    fi
}
hm_kws_num() {
    # $1 = value, $2 = default, $3 = minimum: print $1 only when it is a
    # whole number >= $3, else $2 - so TICK=abc cannot crash the sleep and
    # TICK=0 cannot spin the watcher hot.
    case "$1" in
        '' | *[!0-9]*) printf '%s\n' "$2"; return ;;
    esac
    if [ "$1" -ge "$3" ]; then
        printf '%s\n' "$1"
    else
        printf '%s\n' "$2"
    fi
}
hm_kws_ppid="${PPID:-}"
if [ -z "$hm_kws_ppid" ]; then
    # Greedy match to the LAST ')' - always comm's closer in kernel stat
    # output (comm may itself contain '(' and ')') - then state, then ppid.
    hm_kws_ppid=$(sed -n 's/.*) [^ ]* \([0-9][0-9]*\) .*/\1/p' \
        "/proc/$$/stat" 2>/dev/null) || hm_kws_ppid=
fi
case "$hm_kws_ppid" in
    *[!0-9]*) hm_kws_ppid= ;;  # non-numeric: no watchdog
esac
if [ -n "$hm_kws_ppid" ] && [ "$hm_kws_ppid" -ge 1 ]; then
    hm_kws_child=$$
    (
        set +e
        hm_kws_sig=$(hm_kws_comm_of "$hm_kws_ppid")
        hm_kws_fast=$(hm_kws_num "${HM_KWS_WATCHDOG_FIRST_TICK:-1}" 1 1)
        hm_kws_tick=$(hm_kws_num "${HM_KWS_WATCHDOG_TICK:-5}" 5 1)
        hm_kws_grace=$(hm_kws_num "${HM_KWS_WATCHDOG_GRACE:-2}" 2 0)
        hm_kws_first=1
        while :; do
            # Driver already gone: nothing to guard, do not linger (a
            # launcher whose driver exits immediately must not leave a
            # watcher behind).
            kill -0 "$hm_kws_child" 2>/dev/null || exit 0
            kill -0 "$hm_kws_ppid" 2>/dev/null || break
            # A zombie parent still answers kill -0 (audit finding,
            # 2026-12-05), so state Z - from /proc/stat on Linux, from
            # `ps -o stat=` where /proc is absent (macOS) - counts as
            # dead.
            if [ -r "/proc/$hm_kws_ppid/stat" ]; then
                hm_kws_z=$(sed -n 's/.*) \([^ ]*\) .*/\1/p' \
                    "/proc/$hm_kws_ppid/stat" 2>/dev/null || true)
                [ "$hm_kws_z" = "Z" ] && break
            else
                hm_kws_z=$(ps -o stat= -p "$hm_kws_ppid" 2>/dev/null || true)
                case "$hm_kws_z" in
                    Z*) break ;;
                esac
            fi
            if [ -n "$hm_kws_sig" ]; then
                hm_kws_sig_now=$(hm_kws_comm_of "$hm_kws_ppid")
                if [ -n "$hm_kws_sig_now" ] && [ "$hm_kws_sig_now" != "$hm_kws_sig" ]; then
                    break
                fi
            fi
            # One short first poll so a driver that exits at once is
            # re-checked quickly; steady-state polls use the full tick.
            if [ -n "$hm_kws_first" ]; then
                hm_kws_first=
                sleep "$hm_kws_fast"
            else
                sleep "$hm_kws_tick"
            fi
        done
        kill -TERM "$hm_kws_child" 2>/dev/null
        # Grace as a 1 s poll: the escalation still honors the full grace,
        # but the wait ends within ~1 s of the driver's actual death
        # instead of always sleeping it out.
        hm_kws_n=0
        while kill -0 "$hm_kws_child" 2>/dev/null; do
            [ "$hm_kws_n" -ge "$hm_kws_grace" ] && break
            sleep 1
            hm_kws_n=$((hm_kws_n + 1))
        done
        kill -KILL "$hm_kws_child" 2>/dev/null
        exit 0
    ) </dev/null >/dev/null 2>&1 &
fi
# hm-kws parent watchdog: END
exec ./ld-linux-aarch64.so.1 --library-path . ./hm-kws "$@"
