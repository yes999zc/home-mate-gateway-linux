#!/bin/sh
set -eu
cd "$(dirname "$0")"
name=lx06
[ ! -s /data/hm/state/device-id ] || name=$(cat /data/hm/state/device-id)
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
exec ./ld-linux-aarch64.so.1 --library-path . ./hm-kws "$@"
