#!/bin/sh
# Pack-time capability and provenance gate for hm-kws + launcher pairs.
# Usage: kws/check.sh <repo> <launcher> <driver> [--require-provenance]
set -eu

if [ "$#" -lt 3 ]; then
    echo "usage: $0 <repo> <launcher> <driver> [--require-provenance]" >&2
    exit 2
fi

repo=$1
launcher=$2
driver=$3
shift 3
require_prov=0
for arg in "$@"; do
    case "$arg" in
        --require-provenance) require_prov=1 ;;
        *) echo "check.sh: unknown argument $arg" >&2; exit 2 ;;
    esac
done

python3 - "$repo" "$launcher" "$driver" "$require_prov" <<'PY'
import hashlib
import json
import pathlib
import re
import sys

repo = pathlib.Path(sys.argv[1])
launcher = pathlib.Path(sys.argv[2])
driver = pathlib.Path(sys.argv[3])
require_prov = sys.argv[4] == "1"

rebuild_hint = "rebuild with SHERPA_PKG=... ./kws/build.sh"

if not launcher.is_file():
    sys.exit(f"check.sh: launcher not found: {launcher}")
if not driver.is_file():
    sys.exit(f"check.sh: driver not found: {driver} ({rebuild_hint})")

driver_bytes = driver.read_bytes()
LOADER_ONLY_OPTS = {"--library-path"}
opts = set()
for raw_line in launcher.read_text(encoding="utf-8").splitlines():
    line = raw_line.strip()
    if not line or line.startswith("#"):
        continue
    code_part = line.split(" #", 1)[0]
    for m in re.finditer(r"(?<![A-Za-z0-9_-])(--[a-z][a-z0-9-]+)", code_part):
        opt = m.group(1)
        if opt not in LOADER_ONLY_OPTS:
            opts.add(opt)

missing = sorted(opt for opt in opts if opt.encode("ascii") not in driver_bytes)
if missing:
    sys.exit(
        f"stale hm-kws: {driver} is missing launcher option(s) {', '.join(missing)} "
        f"required by {launcher} -- {rebuild_hint}"
    )

driver_src = repo / "kws" / "driver.c"
prov_path = pathlib.Path(str(driver) + ".build.json")
if prov_path.is_file():
    try:
        prov = json.loads(prov_path.read_text(encoding="utf-8"))
    except Exception as exc:
        sys.exit(f"check.sh: invalid provenance JSON at {prov_path}: {exc}")
    actual_bin_sha = hashlib.sha256(driver_bytes).hexdigest()
    if prov.get("binary_sha256") != actual_bin_sha:
        sys.exit(f"stale hm-kws: binary_sha256 mismatch in {prov_path} -- {rebuild_hint}")
    if not driver_src.is_file():
        sys.exit(f"check.sh: kws/driver.c not found at {driver_src}")
    actual_src_sha = hashlib.sha256(driver_src.read_bytes()).hexdigest()
    if prov.get("driver_sha256") != actual_src_sha:
        sys.exit(f"stale hm-kws: built from a different kws/driver.c -- {rebuild_hint}")
elif require_prov:
    sys.exit(f"stale hm-kws: missing provenance file {prov_path} (built from a different kws/driver.c) -- {rebuild_hint}")

print(
    f"PASS  kws/check.sh: {driver.name} matches {launcher.name} "
    f"({len(opts)} option(s), provenance={'verified' if prov_path.is_file() else 'unchecked'})"
)
PY
