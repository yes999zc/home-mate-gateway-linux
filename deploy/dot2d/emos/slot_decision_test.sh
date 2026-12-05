#!/bin/sh
# Reproducible A/B drill for the supervisor policy and kws/run.sh VAD flag gating.
# A failed new slot rolls back to the other firmware slot. A second
# failure stays there. The string "echomuse" is not a decision.
set -eu
cd "$(dirname "$0")"
# shellcheck disable=SC1091
. ./slot_decision.sh

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

[ "$(slot_decision audio_b 1)" = "swap audio_a" ] || fail "audio_b round 1 must roll back to audio_a"
[ "$(slot_decision audio_a 1)" = "swap audio_b" ] || fail "audio_a round 1 must roll to audio_b"
second=$(slot_decision audio_a 2)
[ "$second" = "stay-error audio_a" ] || fail "second exhaustion must stay on audio_a, got $second"
printf '%s\n' "$second" | grep -qi echomuse && fail "EchoMuse leaked into the decision"

for script in start_server.sh ../direct/start_server.sh; do
    [ -f "$script" ] || continue
    if grep -n -E '^[^#]*ECHOMUSE_FALLBACK|^[^#]*exec[[:space:]].*(echomuse|EchoMuse)' "$script"; then
        fail "$script still execs or names the EchoMuse fallback"
    fi
done

# Regression check (#219 Slice 2): kws/run.sh must NOT mount --vad-model by default
# on Dot2 even when model/silero_vad.onnx is present on disk, unless KWS_VAD_MODEL
# is explicitly set (!= "off") to an existing file.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM
mkdir -p "$tmp/hm-kws/model"
: > "$tmp/hm-kws/model/silero_vad.onnx"
printf 'dot2-d\n' > "$tmp/device-id"
cat > "$tmp/hm-kws/ld-linux-aarch64.so.1" <<'EOF'
#!/bin/sh
[ -n "${CALL_LOG:-}" ] && printf 'call\n' >> "$CALL_LOG"
case " $* " in
    *" --version "*) exit 2 ;;
esac
printf '%s\n' "$*"
EOF
chmod +x "$tmp/hm-kws/ld-linux-aarch64.so.1"
sed "s|/data/local/tmp/hm-kws|$tmp/hm-kws|g; s|/data/local/tmp/hm-direct/device-id|$tmp/device-id|g" \
    ../../../kws/run.sh > "$tmp/hm-kws/run_under_test.sh"
chmod +x "$tmp/hm-kws/run_under_test.sh"

call_log="$tmp/dot2-default.calls"
out_default=$(env -u KWS_VAD_MODEL -u HM_KWS_GAIN CALL_LOG="$call_log" /bin/sh "$tmp/hm-kws/run_under_test.sh")
printf '%s\n' "$out_default" | grep -q -- '--vad-model' && \
    fail "kws/run.sh must not pass --vad-model when KWS_VAD_MODEL is unset: $out_default"
printf '%s\n' "$out_default" | grep -q -- '--kws-gain' && \
    fail "kws/run.sh must not pass --kws-gain by default: $out_default"
[ "$(wc -l < "$call_log" | tr -d ' ')" = "1" ] || \
    fail "kws/run.sh default path must exec once without probing --version"

out_off=$(KWS_VAD_MODEL=off /bin/sh "$tmp/hm-kws/run_under_test.sh")
printf '%s\n' "$out_off" | grep -q -- '--vad-model' && \
    fail "kws/run.sh must not pass --vad-model when KWS_VAD_MODEL=off: $out_off"

out_on=$(KWS_VAD_MODEL=model/silero_vad.onnx /bin/sh "$tmp/hm-kws/run_under_test.sh")
printf '%s\n' "$out_on" | grep -q -- '--vad-model model/silero_vad.onnx' || \
    fail "kws/run.sh must pass --vad-model when KWS_VAD_MODEL names an existing file: $out_on"

# Dot2 HM_KWS_GAIN=2.5 against a pre-capability stub -> flag dropped + stderr warning, still execs
err_file="$tmp/dot2-old.err"
out_old=$(HM_KWS_GAIN=2.5 /bin/sh "$tmp/hm-kws/run_under_test.sh" 2>"$err_file")
printf '%s\n' "$out_old" | grep -q -- '--kws-gain' && \
    fail "kws/run.sh must drop --kws-gain for a pre-capability driver: $out_old"
printf '%s\n' "$out_old" | grep -q -- './hm-kws' || \
    fail "kws/run.sh must still exec hm-kws when degrading: $out_old"
grep -q -- 'HM_KWS_GAIN=2.5 ignored' "$err_file" || \
    fail "kws/run.sh must warn on stderr when ignoring HM_KWS_GAIN"

# Cap-aware stub -> --kws-gain 2.5 is passed
cat > "$tmp/hm-kws/ld-linux-aarch64.so.1" <<'EOF'
#!/bin/sh
case " $* " in
    *" --version "*) printf 'hm-kws 0.2.2 caps=kws-gain\n'; exit 0 ;;
esac
printf '%s\n' "$*"
EOF
chmod +x "$tmp/hm-kws/ld-linux-aarch64.so.1"
out_cap=$(HM_KWS_GAIN=2.5 /bin/sh "$tmp/hm-kws/run_under_test.sh")
printf '%s\n' "$out_cap" | grep -q -- '--kws-gain 2.5' || \
    fail "kws/run.sh must pass --kws-gain 2.5 to a capable driver: $out_cap"

# LX06 launcher drills (deploy/lx06/kws-run.sh)
mkdir -p "$tmp/lx06-kws"
printf 'vad-stub\n' > "$tmp/lx06-kws/silero_vad.onnx"
sed "s|/data/hm/state/device-id|$tmp/device-id|g; s|/tmp/hm/silero_vad.onnx|$tmp/lx06-kws/silero_vad.onnx|g" \
    ../../lx06/kws-run.sh > "$tmp/lx06-kws/kws-run.sh"
chmod +x "$tmp/lx06-kws/kws-run.sh"

# (a) pre-capability driver -> degrades to unity gain with stderr warning
cat > "$tmp/lx06-kws/ld-linux-aarch64.so.1" <<'EOF'
#!/bin/sh
case " $* " in
    *" --version "*) exit 2 ;;
esac
printf '%s\n' "$*"
EOF
chmod +x "$tmp/lx06-kws/ld-linux-aarch64.so.1"
lx_err="$tmp/lx06-old.err"
lx_old=$(env -u HM_KWS_GAIN /bin/sh "$tmp/lx06-kws/kws-run.sh" 2>"$lx_err")
printf '%s\n' "$lx_old" | grep -q -- '--kws-gain' && \
    fail "lx06 kws-run.sh must drop --kws-gain for a pre-capability driver: $lx_old"
printf '%s\n' "$lx_old" | grep -q -- './hm-kws' || \
    fail "lx06 kws-run.sh must still exec hm-kws when degrading: $lx_old"
grep -q -- 'running at unity gain' "$lx_err" || \
    fail "lx06 kws-run.sh must warn on stderr when degrading"

# (b) capable driver -> default gain 2.5 and explicit override
cat > "$tmp/lx06-kws/ld-linux-aarch64.so.1" <<'EOF'
#!/bin/sh
case " $* " in
    *" --version "*) printf 'hm-kws 0.2.2 caps=kws-gain\n'; exit 0 ;;
esac
printf '%s\n' "$*"
EOF
chmod +x "$tmp/lx06-kws/ld-linux-aarch64.so.1"
lx_cap=$(env -u HM_KWS_GAIN /bin/sh "$tmp/lx06-kws/kws-run.sh")
printf '%s\n' "$lx_cap" | grep -q -- '--kws-gain 2.5' || \
    fail "lx06 kws-run.sh must pass --kws-gain 2.5 to a capable driver: $lx_cap"
lx_ov=$(HM_KWS_GAIN=1.8 /bin/sh "$tmp/lx06-kws/kws-run.sh")
printf '%s\n' "$lx_ov" | grep -q -- '--kws-gain 1.8' || \
    fail "lx06 kws-run.sh must honour HM_KWS_GAIN override: $lx_ov"

echo "slot decision drill ok"
