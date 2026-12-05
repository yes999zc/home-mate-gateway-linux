#!/usr/bin/env bash
# Compile, capability-check, and smoke-test kws/driver.c (CI step, PR #96).
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)
if [[ -z "$VERSION" ]]; then
  echo "kws_driver_test: failed to read version from Cargo.toml" >&2
  exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

# 1. Hermetic native smoke (always)
CC_BIN="${CC:-cc}"
"$CC_BIN" -O2 -Wall -Wextra -Werror \
  -DHM_KWS_VERSION="\"$VERSION\"" \
  -DHM_KWS_CAPS="\"kws-gain\"" \
  -I"$ROOT/kws" \
  -o "$TMP/hm-kws-native" \
  "$ROOT/kws/driver.c" "$ROOT/kws/stub_sherpa.c" \
  -lm
python3 "$ROOT/tools/kws_driver_smoke.py" --bin "$TMP/hm-kws-native" --version "$VERSION"

# 2. Exact production cross-build via kws/build.sh when zig is present
if command -v zig >/dev/null 2>&1; then
  mkdir -p "$TMP/sherpa-stub/lib"
  zig cc -target aarch64-linux-gnu.2.17 -shared -fPIC -I"$ROOT/kws" \
    "$ROOT/kws/stub_sherpa.c" -lm \
    -o "$TMP/sherpa-stub/lib/libsherpa-onnx-c-api.so"
  SHERPA_PKG="$TMP/sherpa-stub" OUT="$TMP/hm-kws-aarch64" bash "$ROOT/kws/build.sh"
  python3 - "$TMP/hm-kws-aarch64" "$VERSION" <<'PY'
import pathlib, struct, sys
p = pathlib.Path(sys.argv[1])
ver = sys.argv[2]
data = p.read_bytes()
assert data[:4] == b"\x7fELF", "not an ELF binary"
assert data[4] == 2, f"expected ELF64, got class {data[4]}"
e_machine = struct.unpack_from("<H", data, 18)[0]
assert e_machine == 183, f"expected AArch64 (183), got e_machine={e_machine}"
assert b"--kws-gain" in data, "missing --kws-gain literal"
assert f"hm-kws {ver} caps=".encode("ascii") in data, f"missing hm-kws {ver} caps= literal"
for forbidden in (b"/Users/", b"AI_Workspace"):
    assert forbidden not in data, f"path leak in hm-kws binary: {forbidden!r}"
print(f"PASS  aarch64 ELF64 verified (e_machine=183, ver={ver}, 0 path leaks)")
PY
  "$ROOT/kws/check.sh" "$ROOT" "$ROOT/deploy/lx06/kws-run.sh" "$TMP/hm-kws-aarch64" --require-provenance
  "$ROOT/kws/check.sh" "$ROOT" "$ROOT/kws/run.sh" "$TMP/hm-kws-aarch64" --require-provenance
  # Negative check: missing provenance fails when --require-provenance is set
  cp "$TMP/hm-kws-aarch64" "$TMP/hm-kws-no-prov"
  if "$ROOT/kws/check.sh" "$ROOT" "$ROOT/deploy/lx06/kws-run.sh" "$TMP/hm-kws-no-prov" --require-provenance >/dev/null 2>&1; then
    echo "FAIL: kws/check.sh accepted binary without provenance" >&2
    exit 1
  fi
  echo "PASS  kws/check.sh negative provenance gate"
else
  echo "NOTE  zig not found on PATH; skipping aarch64 cross-build check"
fi
