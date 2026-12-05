#!/usr/bin/env bash
# Build the streaming KWS sidecar for dot2-d (aarch64, glibc).
#
# The device runs glibc binaries through the bundled Debian loader (emOS has
# no /lib/ld-linux-aarch64.so.1), so this cross-builds for aarch64-linux-gnu
# at the same glibc floor the device's bundled libc provides (2.36). The
# sherpa-onnx shared release only needs GLIBC_2.17, verified with strings.
#
# Prereq: the official runtime package next to this script or announced via
# SHERPA_PKG:
#   gh release download v1.12.15 --repo k2-fsa/sherpa-onnx \
#     --pattern 'sherpa-onnx-v1.12.15-linux-aarch64-shared-cpu.tar.bz2'
#   tar xjf sherpa-onnx-v1.12.15-linux-aarch64-shared-cpu.tar.bz2
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
pkg="${SHERPA_PKG:-$here/sherpa-onnx-v1.12.15-linux-aarch64-shared-cpu}"
out="${OUT:-$here/hm-kws}"

if [[ ! -f "$pkg/lib/libsherpa-onnx-c-api.so" ]]; then
  echo "missing sherpa runtime at $pkg (set SHERPA_PKG)" >&2
  exit 1
fi
command -v zig >/dev/null || { echo "zig is required (cargo zigbuild toolchain)" >&2; exit 1; }

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../Cargo.toml" | head -n 1)
if [[ -z "$VERSION" ]]; then
  echo "failed to read workspace version from $here/../Cargo.toml" >&2
  exit 1
fi
CAPS="kws-gain"
TARGET="aarch64-linux-gnu.2.17"

zig cc \
  -target "$TARGET" \
  -O2 \
  -g0 \
  -s \
  -ffile-prefix-map="$here=/hm-kws" \
  -DHM_KWS_VERSION="\"$VERSION\"" \
  -DHM_KWS_CAPS="\"$CAPS\"" \
  -Wall -Wextra \
  -I"$here" \
  -o "$out" \
  "$here/driver.c" \
  -L"$pkg/lib" \
  -lsherpa-onnx-c-api \
  -lm \
  -Wl,-rpath,'$ORIGIN' \
  -Wl,--allow-shlib-undefined

if ! strings "$out" | grep -Fq -- '--kws-gain'; then
  echo "build self-check failed: $out is missing --kws-gain" >&2
  exit 1
fi
if ! strings "$out" | grep -Fq -- "hm-kws $VERSION caps="; then
  echo "build self-check failed: $out is missing hm-kws $VERSION caps=" >&2
  exit 1
fi

ZIG_VER=$(zig version)
python3 - "$out" "$here" "$VERSION" "$CAPS" "$TARGET" "$ZIG_VER" <<'PY'
import datetime, hashlib, json, pathlib, sys

out = pathlib.Path(sys.argv[1])
here = pathlib.Path(sys.argv[2])
version, caps, target, zig_ver = sys.argv[3:7]

def sha256(p: pathlib.Path) -> str:
    return hashlib.sha256(p.read_bytes()).hexdigest()

prov = {
    "version": version,
    "caps": caps,
    "target": target,
    "binary_sha256": sha256(out),
    "driver_sha256": sha256(here / "driver.c"),
    "c_api_sha256": sha256(here / "c-api.h"),
    "build_sh_sha256": sha256(here / "build.sh"),
    "zig_version": zig_ver,
    "built_at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
}
prov_path = pathlib.Path(str(out) + ".build.json")
prov_path.write_text(json.dumps(prov, indent=2, sort_keys=True) + "\n")
print(f"wrote provenance: {prov_path}")
PY

file "$out"
ls -l "$out"
