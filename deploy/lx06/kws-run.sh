#!/bin/sh
set -eu
cd "$(dirname "$0")"
name=lx06
# set -eu audit: a device-id file that exists but cannot be read must not
# abort the launcher before the driver runs - fall back to the default name.
[ ! -s /data/hm/state/device-id ] || { name=$(cat /data/hm/state/device-id 2>/dev/null) || name=lx06; }
model=${KWS_VAD_MODEL:-/tmp/hm/silero_vad.onnx}
[ -s "$model" ] || { echo "[kws] missing LX06 VAD model: $model" >&2; exit 1; }
set -- \
    --tokens model/tokens.txt \
    --encoder model/encoder-epoch-13-avg-2-chunk-16-left-64.int8.onnx \
    --decoder model/decoder-epoch-13-avg-2-chunk-16-left-64.onnx \
    --joiner model/joiner-epoch-13-avg-2-chunk-16-left-64.int8.onnx \
    --keywords-file kw.txt --threshold "${KWS_THRESHOLD:-0.25}" --score "${KWS_SCORE:-3.0}" \
    --l2-threshold "${KWS_L2_THRESHOLD:-0.0}" --l2-score "${KWS_L2_SCORE:-2.20}" \
    --min-wake-ms "${KWS_MIN_WAKE_MS:-400}" --max-wake-ms "${KWS_MAX_WAKE_MS:-1400}" \
    --max-token-gap-ms "${KWS_MAX_TOKEN_GAP_MS:-380}" --l2-min-tokens "${KWS_L2_MIN_TOKENS:-7}" \
    --trailing-blanks 0 --cpu "${KWS_CPU:-3}" --name "$name" \
    --vad-model "$model" \
    --vad-gain 3.0 --vad-min-speech 0.001 --vad-min-silence 0.001
gain="${HM_KWS_GAIN:-2.5}"   # LX06 perimeter array: +8 dB soft-limited KWS input (Issue #95)
caps=$(./ld-linux-aarch64.so.1 --library-path . ./hm-kws --version 2>/dev/null) || caps=
case "$caps" in
    *kws-gain*) set -- "$@" --kws-gain "$gain" ;;
    *) echo "[kws] kws-run.sh: hm-kws has no --kws-gain (caps='$caps'); running at unity gain - repack hm-kws-lx06.tar.xz from this tree" >&2 ;;
esac
# Parent watchdog (2026-12-05 orphan leak): same contract as kws/run.sh - if
# the gateway dies without stopping us (SIGKILL to our pid only, panic,
# abandonment), this watcher captures the ORIGINAL parent pid and kills the
# driver once `kill -0` stops seeing it; it exits when the driver is already
# gone so a deploy reload never leaves a stray watcher, and it releases
# stdin/stdout/stderr so the gateway's reader thread still sees stdout EOF.
# It must be forked BEFORE the exec (the fork survives it as a separate
# process). The parent's process name comes from /proc/<pid>/comm (always
# present on the devices; BusyBox ps supports -o but rejects -p, so
# `ps -o comm= -p PID` is unusable there), falling back to ps on hosts
# without /proc (macOS), and the reuse guard is skipped when neither can
# answer. A zombie parent still answers `kill -0`, so state Z - from
# /proc/stat on Linux, from `ps -o stat=` where /proc is absent - is
# treated as dead too (audit finding, 2026-12-05).
# INVARIANT: watchdog failure can never prevent driver start. POSIX (XCU
# 2.5.3) mandates PPID and BusyBox ash sets it, so the :- guard is
# defense-in-depth (not an acknowledged live crash path); if PPID were
# somehow unset it is re-derived from /proc/$$/stat, a non-numeric or zero
# PPID disables the watcher, and if all of that yields nothing the watchdog
# is skipped and the driver is exec'd directly.
# HM_KWS_WATCHDOG_TICK / _GRACE / _FIRST_TICK override the poll interval,
# the TERM->KILL grace and the short first poll (defaults 5s/2s/1s,
# validated as whole numbers so TICK=abc or TICK=0 cannot crash or
# hot-spin the watcher; the grace is polled at 1 s steps and ends within
# ~1 s of the driver's actual death).
# Contract-tested by tools/kws_watchdog_test.sh; set -eu is why the subshell
# starts with `set +e` and every kill/cat/ps/sed carries `|| true`/redirects.
# The block between the BEGIN/END markers below must be mirrored
# byte-for-byte in kws/run.sh - both the contract test and the Rust fixture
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
