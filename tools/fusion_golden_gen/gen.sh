#!/usr/bin/env bash
# Freeze (or verify) the Dot2 mixer digests from main AS COMPILED.
#
# The in-crate test compares production against a verbatim copy of the main
# mixer (layer A). A copy can be "fixed" to match a buggy production change;
# a digest produced by running the main code itself cannot. This script makes
# that digest:
#
#   tools/fusion_golden_gen/gen.sh           # regenerate the fixture
#   tools/fusion_golden_gen/gen.sh --check   # verify reference + fixture, write nothing
#
# It needs the base commit in the local history (a full clone), so it is a
# maintainer step, not a CI step.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
HERE=$(cd "$(dirname "$0")" && pwd)
BASE=56b8aa4035f3
BASE_PATH=crates/gateway/src/firmware/aec/fusion.rs
RANGE=15,119
AEC_DIR="$ROOT/crates/gateway/src/firmware/aec"
REFERENCE="$AEC_DIR/fusion_reference_main.rs"
FIXTURE="$AEC_DIR/fusion_golden_main_$BASE.txt"

body() { git -C "$ROOT" show "$BASE:$BASE_PATH" | sed -n "${RANGE}p"; }

# 1. The committed reference copy must still be the verbatim extract.
if ! diff <(body) <(sed '1,/^$/d' "$REFERENCE") >/dev/null; then
  echo "FAIL  $REFERENCE is no longer the verbatim $BASE:$BASE_PATH lines $RANGE" >&2
  echo "      it was edited by hand; rebuild it from the header plus: git show $BASE:$BASE_PATH | sed -n '${RANGE}p'" >&2
  exit 1
fi
echo "PASS  fusion_reference_main.rs is the verbatim $BASE:$BASE_PATH lines $RANGE"

# 2. Compile the main mixer in a throwaway crate and print its digests.
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT INT TERM
mkdir -p "$WORK/src"
body > "$WORK/src/fusion_main.rs"
cp "$HERE/main.rs" "$WORK/src/main.rs"
cp "$AEC_DIR/fusion_golden_scenarios.rs" "$WORK/src/fusion_golden_scenarios.rs"
cat > "$WORK/Cargo.toml" <<'TOML'
[package]
name = "fusion-golden-gen"
version = "0.0.0"
edition = "2021"

[profile.release]
opt-level = 3
TOML
NEW="$WORK/fixture.txt"
(cd "$WORK" && cargo run --release --quiet --offline) > "$NEW" 2>"$WORK/err.log" \
  || { cat "$WORK/err.log" >&2; exit 1; }

if [[ "${1:-}" == "--check" ]]; then
  if diff -u "$FIXTURE" "$NEW" >/dev/null; then
    echo "PASS  fixture is exactly what $BASE produces"
  else
    echo "FAIL  $FIXTURE differs from what $BASE produces; rerun without --check and review" >&2
    diff -u "$FIXTURE" "$NEW" | head -40 >&2 || true
    exit 1
  fi
  exit 0
fi

cp "$NEW" "$FIXTURE"
echo "wrote $FIXTURE ($(grep -vc '^#' "$FIXTURE") digest lines)"
