#!/usr/bin/env bash
# Regression test for the KWS launcher parent watchdog (fix/kws-orphan-watchdog, 2026-12-05).
#
# Leak it guards against: the gateway spawns `kws/run.sh` (or the LX06
# `kws-run.sh`), which execs hm-kws. A healthy driver exits on the gateway's
# death via stdin EOF, but launcher scripts that never read stdin (the test
# fixtures - six `/bin/sh .../kws/run.sh` orphans, ppid 1, from the
# `hm-fw-north-audit-retreat-order` family, found on the dev machine on
# 2026-12-05 morning) and drivers wedged so they no longer act on EOF used
# to outlive the gateway with nobody left to signal them. Both launchers now
# fork a parent watchdog before the exec: it watches the ORIGINAL parent
# pid and kills the driver once `kill -0` stops seeing it.
#
# How this test works: the launchers cannot run natively (device paths,
# bundled loader), so - exactly like tools/slot_decision_test.sh - the device
# paths are sed-swapped into a temp bundle and `ld-linux-aarch64.so.1` /
# `hm-kws` are faked by a stub script. The stub plays a long-running driver.
# A throwaway "gateway" shell spawns the launcher and records both pids; the
# test then SIGKILLs the gateway and asserts the driver is reaped by the
# watchdog within a few seconds, that nothing fires while the gateway is
# alive, that a stubborn driver is SIGKILL-escalated, that the documented
# production-default tick (5s) is exercised with the knobs set explicitly,
# that a watcher whose driver already exited cleans itself up via the
# child-gone cap (gateway kept alive to prove it), that stdout EOF reaches
# the gateway at driver death while the watcher still runs (the held-pipe
# regression this test exists to catch), and that garbage knob values
# (TICK=abc) fall back to the defaults instead of crashing or hot-spinning.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TMP=$(mktemp -d)

GW=
DRV=

cleanup() {
    [ -n "$GW" ] && kill -9 "$GW" 2>/dev/null || true
    [ -n "$DRV" ] && kill -9 "$DRV" 2>/dev/null || true
    # Stray watchdog subshells carry a bundle path under $TMP in their argv.
    pkill -9 -f "$TMP" 2>/dev/null || true
    rm -rf "$TMP"
}
trap cleanup EXIT INT TERM

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

alive() {
    kill -0 "$1" 2>/dev/null
}

# wait_gone <pid> <loops>: return 1 if the pid is still alive after
# loops*0.1 seconds.
wait_gone() {
    local pid=$1 loops=$2 i=0
    while alive "$pid"; do
        i=$((i + 1))
        [ "$i" -ge "$loops" ] && return 1
        sleep 0.1
    done
    return 0
}

# assert_no_watcher: no leftover launcher/watcher process of THIS test whose
# argv ends with one of our bundles' run_under_test.sh (a forked watchdog
# subshell keeps the launcher's argv; the gateway pair-sh carries pid-file
# args after the launcher path, so it never matches this anchored pattern).
# Scoped to $TMP on purpose: other suites on the same runner (e.g.
# slot_decision_test.sh) legitimately keep their own short-lived watchers
# for up to a couple of seconds after their launcher returns.
assert_no_watcher() {
    if pgrep -f "$TMP.*run_under_test\.sh$" > /dev/null 2>&1; then
        pgrep -afl "$TMP.*run_under_test\.sh$" || true
        fail "leftover launcher/watcher processes remain"
    fi
}

# start_pair <launcher> <tag> [no-alive-check] [keepalive]: spawn a
# throwaway gateway shell that starts the launcher and records both pids;
# sets GW and DRV. With "no-alive-check" the driver is allowed to have
# exited already (the self-clean scenario launches a stub that exits
# immediately). With "keepalive" the gateway sleeps in the background after
# recording, so it demonstrably OUTLIVES an already-exited driver - that is
# what makes the watcher's child-gone cap observable (otherwise the gateway
# exits with its driver and the watcher's parent-death path fires instead).
start_pair() {
    local launcher=$1 tag=$2 check=${3:-} keepalive=${4:-}
    rm -f "$TMP/$tag.gw.pid" "$TMP/$tag.drv.pid"
    sh -c '
        echo $$ > "$1"
        sh "$2" </dev/null >/dev/null 2>&1 &
        echo $! > "$3"
        [ -z "$4" ] || sleep 30 &
        wait
    ' "hm-$tag-gateway" "$TMP/$tag.gw.pid" "$launcher" "$TMP/$tag.drv.pid" "$keepalive" &
    disown
    for _ in $(seq 1 100); do
        [ -s "$TMP/$tag.gw.pid" ] && [ -s "$TMP/$tag.drv.pid" ] && break
        sleep 0.05
    done
    [ -s "$TMP/$tag.gw.pid" ] && [ -s "$TMP/$tag.drv.pid" ] || fail "$tag: launcher pair never started"
    GW=$(cat "$TMP/$tag.gw.pid")
    DRV=$(cat "$TMP/$tag.drv.pid")
    if [ "$check" != "no-alive-check" ]; then
        alive "$DRV" || fail "$tag: driver not running right after launch"
    fi
}

# kill_gateway_and_assert_reaped <tag> <loops>: SIGKILL the gateway shell and
# require the driver pid to disappear within loops*0.1 s (the watchdog must
# do this - nobody else knows or kills the orphaned driver).
kill_gateway_and_assert_reaped() {
    local tag=$1 loops=$2
    kill -9 "$GW"
    alive "$DRV" || fail "$tag: driver already gone before the watchdog could act (harness bug)"
    wait_gone "$DRV" "$loops" || fail "$tag: driver survived the gateway SIGKILL (watchdog did not reap it)"
}

# Fake hm-kws via the bundled-loader entrypoint, the same shape
# slot_decision_test.sh uses. Env knobs:
#   STUB_IGNORE_TERM=1  driver ignores SIGTERM (tests the SIGKILL escalation)
#   STUB_EXIT_NOW=1     driver exits immediately, after one stdout marker
#                       line (tests the watcher self-clean and the EOF path)
cat > "$TMP/ld-linux-aarch64.so.1" <<'EOF'
#!/bin/sh
case " $* " in
    *" --version "*)
        printf 'hm-kws stub caps: kws-gain vad-model\n'
        exit 0 ;;
esac
if [ -n "${STUB_IGNORE_TERM:-}" ]; then
    trap '' TERM
fi
if [ -n "${STUB_EXIT_NOW:-}" ]; then
    # Optional pre-exit delay: with a delay + TICK=3 the EOF-at-death
    # scenario can discriminate a healthy pipe (EOF within ~0.5s of the
    # driver's death) from a watcher-held pipe (EOF delayed until the
    # watcher exits, >= TICK later).
    case "${STUB_EXIT_DELAY:-0}" in
        '' | *[!0-9]*) sleep 0 ;;
        *) [ "${STUB_EXIT_DELAY}" -ge 1 ] && sleep "${STUB_EXIT_DELAY}" ;;
    esac
    printf 'final-line\n'
    exit 0
fi
while :; do
    sleep 1
done
EOF
chmod +x "$TMP/ld-linux-aarch64.so.1"

# --- dot2 bundle: kws/run.sh with device paths swapped ------------------------------
dot2=$TMP/dot2
mkdir -p "$dot2/model"
: > "$dot2/model/tokens.txt"
cp "$TMP/ld-linux-aarch64.so.1" "$dot2/ld-linux-aarch64.so.1"
printf 'dot2-d\n' > "$TMP/device-id"
sed "s|/data/local/tmp/hm-kws|$dot2|g; s|/data/local/tmp/hm-direct/device-id|$TMP/device-id|g" \
    "$ROOT/kws/run.sh" > "$dot2/run_under_test.sh"
chmod +x "$dot2/run_under_test.sh"

# --- lx06 bundle: deploy/lx06/kws-run.sh + VAD model file ----------------------------
lx06=$TMP/lx06
mkdir -p "$lx06"
cp "$TMP/ld-linux-aarch64.so.1" "$lx06/ld-linux-aarch64.so.1"
printf 'vad-stub\n' > "$TMP/silero_vad.onnx"   # lx06 launcher requires [ -s ]
cp "$ROOT/deploy/lx06/kws-run.sh" "$lx06/run_under_test.sh"
chmod +x "$lx06/run_under_test.sh"

# 0. canonical-block identity (audit B5): the Rust fixture harness extracts
#    the kws/run.sh watchdog block verbatim, so the two launchers' copies
#    must stay byte-identical or the bundles would ship two watchdogs.
sed -n '/^# hm-kws parent watchdog: BEGIN/,/^# hm-kws parent watchdog: END$/p' \
    "$ROOT/kws/run.sh" > "$TMP/block_dot2.txt"
sed -n '/^# hm-kws parent watchdog: BEGIN/,/^# hm-kws parent watchdog: END$/p' \
    "$ROOT/deploy/lx06/kws-run.sh" > "$TMP/block_lx06.txt"
[ -s "$TMP/block_dot2.txt" ] || fail "watchdog BEGIN/END markers missing in kws/run.sh"
diff "$TMP/block_dot2.txt" "$TMP/block_lx06.txt" > /dev/null \
    || fail "watchdog block diverged between kws/run.sh and deploy/lx06/kws-run.sh (byte-identical mirror required)"
echo "PASS  canonical watchdog block byte-identical in both launchers"

# Watchdog fast lane: 1s poll, 1s TERM->KILL grace (the launchers' defaults
# stay 5s/2s; only this test runs them faster).
export HM_KWS_WATCHDOG_TICK=1
export HM_KWS_WATCHDOG_GRACE=1

# 1. dot2 graceful path: gateway death reaps the driver; nothing may fire
#    while the gateway is alive.
start_pair "$dot2/run_under_test.sh" "dot2a"
sleep 3
alive "$DRV" || fail "dot2 graceful: watchdog fired while the gateway was still alive (false fire)"
kill_gateway_and_assert_reaped "dot2 graceful" 60
sleep 2
GW=
DRV=
assert_no_watcher
echo "PASS  dot2 kws/run.sh: gateway SIGKILL reaps the driver; no false fire while alive"

# 2. dot2 stubborn driver: the driver ignores SIGTERM, so the watcher must
#    escalate to SIGKILL after the grace period (the deploy-contract shape:
#    a sidecar that cannot be stopped must still not outlive the gateway).
STUB_IGNORE_TERM=1
export STUB_IGNORE_TERM
start_pair "$dot2/run_under_test.sh" "dot2b"
unset STUB_IGNORE_TERM
sleep 2
alive "$DRV" || fail "dot2 stubborn: driver died before any signal was sent"
kill_gateway_and_assert_reaped "dot2 stubborn" 80
sleep 2
GW=
DRV=
assert_no_watcher
echo "PASS  dot2 kws/run.sh: TERM-ignoring driver is SIGKILL-escalated after the grace period"

# 2b. production defaults, set explicitly: one stubborn-driver run with
#     FIRST_TICK=1 / TICK=5 / GRACE=2 pinned so the documented 5s
#     steady-state tick is exercised end-to-end at least once (the other
#     scenarios run the 1s fast lane).
STUB_IGNORE_TERM=1
export STUB_IGNORE_TERM
HM_KWS_WATCHDOG_FIRST_TICK=1
HM_KWS_WATCHDOG_TICK=5
HM_KWS_WATCHDOG_GRACE=2
export HM_KWS_WATCHDOG_FIRST_TICK HM_KWS_WATCHDOG_TICK HM_KWS_WATCHDOG_GRACE
start_pair "$dot2/run_under_test.sh" "dot2d"
unset STUB_IGNORE_TERM HM_KWS_WATCHDOG_FIRST_TICK HM_KWS_WATCHDOG_TICK HM_KWS_WATCHDOG_GRACE
sleep 2
alive "$DRV" || fail "dot2 defaults: driver died before any signal was sent"
kill_gateway_and_assert_reaped "dot2 defaults" 120
sleep 2
GW=
DRV=
assert_no_watcher
echo "PASS  dot2 kws/run.sh: explicit defaults (first=1/tick=5/grace=2) reap a TERM-ignoring driver"

# 3. watcher self-clean with a SURVIVING gateway: the driver exits on its
#    own while the gateway demonstrably stays alive, so the ONLY path that
#    can end the watcher is its child-gone cap (not the parent-death fire,
#    which is what the gateway's natural exit would have proven instead).
STUB_EXIT_NOW=1
export STUB_EXIT_NOW
start_pair "$dot2/run_under_test.sh" "dot2c" no-alive-check keepalive
unset STUB_EXIT_NOW
wait_gone "$DRV" 20 || fail "dot2 self-clean: stub driver did not exit on its own"
alive "$GW" || fail "dot2 self-clean: gateway did not outlive the driver (scenario no longer proves the child-gone cap)"
sleep 3
assert_no_watcher
alive "$GW" || fail "dot2 self-clean: gateway died before the watcher self-clean could be attributed to the child-gone cap"
kill -9 "$GW"
GW=
DRV=
echo "PASS  dot2 kws/run.sh: watcher exits via the child-gone cap while its parent gateway is still alive"

# 3b. stdout EOF at driver death (the held-pipe regression): the gateway
#     READS the launcher's stdout through a plain pipeline and must see EOF
#     - with exactly the driver's exit-marker line - promptly at driver
#     death. Discriminator (timing, on purpose): the driver waits 2s before
#     its final write+exit and the watcher tick is pinned to 3s, so a
#     healthy pipe delivers EOF within ~3s of launch, while a watcher that
#     held its inherited stdout pipe would delay EOF until its own exit
#     (>= launch + 2s driver delay + 3s tick = >= 5s) and the latency
#     assertion below fails. (A plain pipeline instead of a FIFO: FIFO open
#     rendezvous proved flaky under /bin/sh on macOS, and this scenario
#     needs no driver pid at all.)
STUB_EXIT_NOW=1
STUB_EXIT_DELAY=2
HM_KWS_WATCHDOG_TICK=3
export STUB_EXIT_NOW STUB_EXIT_DELAY HM_KWS_WATCHDOG_TICK
linecnt="$TMP/eof.lines"
rm -f "$linecnt"
launch_epoch=$(date +%s)
sh -c '
    echo $$ > "$1"
    sh "$2" 2>/dev/null | {
        while IFS= read -r _; do :; done
        date +%s > "$3"
    } &
    sleep 30 &
    wait
' "hm-eof-gateway" "$TMP/eof.gw.pid" "$dot2/run_under_test.sh" "$linecnt" &
disown
for _ in $(seq 1 100); do
    [ -s "$TMP/eof.gw.pid" ] && break
    sleep 0.05
done
[ -s "$TMP/eof.gw.pid" ] || fail "eof: gateway never started"
GW=$(cat "$TMP/eof.gw.pid")
DRV=
eof_seen=
for _ in $(seq 1 60); do
    if [ -s "$linecnt" ]; then
        eof_seen=1
        break
    fi
    sleep 0.1
done
[ -n "$eof_seen" ] || fail "eof: gateway reader never saw EOF - something holds the launcher's stdout pipe past the driver's death"
eof_lag=$(($(cat "$linecnt") - launch_epoch))
[ "$eof_lag" -le 3 ] || fail "eof: EOF arrived ${eof_lag}s after launch - the watcher held the stdout pipe past the driver's death (healthy: <=3s, held-pipe: >=5s)"
alive "$GW" || fail "eof: gateway died during the EOF check"
kill -9 "$GW"
GW=
DRV=
unset STUB_EXIT_NOW STUB_EXIT_DELAY HM_KWS_WATCHDOG_TICK
sleep 2
assert_no_watcher
echo "PASS  dot2 kws/run.sh: stdout EOF (with the exit marker line) reaches the gateway within ${eof_lag}s of launch - no held pipe"

# 4. lx06 graceful path: same contract for deploy/lx06/kws-run.sh, including
#    the always-run --version caps probe before the exec.
KWS_VAD_MODEL="$TMP/silero_vad.onnx"
export KWS_VAD_MODEL
start_pair "$lx06/run_under_test.sh" "lx06a"
sleep 3
alive "$DRV" || fail "lx06 graceful: watchdog fired while the gateway was still alive (false fire)"
kill_gateway_and_assert_reaped "lx06 graceful" 60
sleep 2
GW=
DRV=
assert_no_watcher
echo "PASS  lx06 kws-run.sh: gateway SIGKILL reaps the driver; no false fire while alive"

# 5. knob validation (audit B4): TICK/FIRST_TICK=abc must fall back to the
#    documented defaults (5s/1s) instead of crashing the sleeps or
#    hot-spinning the watcher. Deterministic observable: in steady state the
#    watcher's child is the tick sleep, and its argument must be the default
#    `sleep 5` - a broken validator would try `sleep abc`, which fails
#    instantly and never appears as a child process.
HM_KWS_WATCHDOG_TICK=abc
HM_KWS_WATCHDOG_FIRST_TICK=abc
export HM_KWS_WATCHDOG_TICK HM_KWS_WATCHDOG_FIRST_TICK
start_pair "$dot2/run_under_test.sh" "dot2e"
unset HM_KWS_WATCHDOG_TICK HM_KWS_WATCHDOG_FIRST_TICK
wpid=
for _ in $(seq 1 50); do
    wpid=$(pgrep -f "$TMP.*run_under_test\.sh$" | head -1)
    [ -n "$wpid" ] && break
    sleep 0.1
done
[ -n "$wpid" ] || fail "dot2 knob validation: watcher process not found"
default_tick_seen=
for _ in $(seq 1 70); do
    if ps -o args= -p "$(pgrep -P "$wpid" 2>/dev/null)" 2>/dev/null | grep -q "sleep 5"; then
        default_tick_seen=1
        break
    fi
    sleep 0.1
done
[ -n "$default_tick_seen" ] || fail "dot2 knob validation: TICK=abc did not fall back to the default 5s tick"
kill_gateway_and_assert_reaped "dot2 knob validation" 120
sleep 2
GW=
DRV=
assert_no_watcher
echo "PASS  dot2 kws/run.sh: TICK/FIRST_TICK=abc validated to the default 5s/1s tick (watcher runs 'sleep 5'); end-to-end reap still green"

echo "kws_watchdog_test: all scenarios passed"
