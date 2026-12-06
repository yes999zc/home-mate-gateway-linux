#!/usr/bin/env python3
"""Binary local-path, private-IP, and private-repo leak gate for shipped gateway/bundle artifacts.

Scans printable ASCII sequences (equivalent to `strings -a`) directly in Python to avoid
shell pipeline / SIGPIPE issues, and exits non-zero if any forbidden pattern is found.
"""
import argparse
import io
import os
import re
import sys
import tarfile

PRINTABLE_RE = re.compile(rb"[\x20-\x7e]{4,}")

LITERAL_PATTERNS = (
    ("macos_users_path", "/Users/"),
    ("cargo_registry_path", "/.cargo/registry"),
    ("cargo_git_path", "/.cargo/git"),
    ("private_lan_ip", "192.168.5."),
    ("tailscale_ip", "100.67."),
)

PRIVATE_REPO_RE = re.compile(
    r"home-mate-device-gateway-b(?![a-z0-9])|home[- ]mate[- ]b(?![a-z0-9])",
    re.IGNORECASE,
)


def has_disallowed_linux_home(text: str) -> bool:
    for m in re.finditer(r"/home/", text):
        prefix = text[: m.start()]
        if prefix.endswith("/services") or prefix.endswith("services"):
            continue
        return True
    return False


def scan_bytes(data: bytes, extra_forbidden=None):
    hits = []
    extra = [s for s in (extra_forbidden or []) if s and len(s) >= 5]
    for m in PRINTABLE_RE.finditer(data):
        text = m.group(0).decode("ascii", errors="ignore")
        matched = False
        for kind, needle in LITERAL_PATTERNS:
            if needle in text:
                hits.append((kind, text))
                matched = True
                break
        if matched:
            if len(hits) >= 20:
                break
            continue
        if has_disallowed_linux_home(text):
            hits.append(("linux_home_path", text))
        elif PRIVATE_REPO_RE.search(text):
            hits.append(("private_repo_ref", text))
        else:
            for token in extra:
                if token in text:
                    hits.append(("workspace_token", text))
                    break
        if len(hits) >= 20:
            break
    return hits


def scan_file(path: str, extra_forbidden=None):
    with open(path, "rb") as f:
        data = f.read()
    return scan_bytes(data, extra_forbidden=extra_forbidden)


def scan_tar_xz(path: str, extra_forbidden=None):
    """Scan every regular file inside a .tar.xz archive for forbidden leaks."""
    hits = []
    with tarfile.open(path, "r:xz") as tf:
        for member in tf.getmembers():
            if not member.isfile():
                continue
            fh = tf.extractfile(member)
            if fh is None:
                continue
            data = fh.read()
            for kind, sample in scan_bytes(data, extra_forbidden=extra_forbidden):
                hits.append((f"{member.name}:{kind}", sample))
                if len(hits) >= 20:
                    return hits
    return hits


def self_test() -> int:
    clean = b"\x00/src/crates/gateway/src/main.rs\x00/api/v0/config/services/home/test\x00/cargo/registry/foo\x00"
    assert scan_bytes(clean) == [], f"unexpected hits on clean sample: {scan_bytes(clean)}"
    dirty_samples = [
        b"/Users/alice/work/foo",
        b"/home/runner/work/foo",
        b"/opt/build/.cargo/registry/src/index",
        b"/opt/build/.cargo/git/checkouts/foo",
        b"http://192.168.5.10:8932",
        b"http://100.67.1.2:8932",
        b"yes999zc/home-mate-b",
        b"projects/home mate b/src",
        b"yes999zc/home-mate-device-gateway-b",
    ]
    for sample in dirty_samples:
        hits = scan_bytes(sample)
        assert hits, f"missed leak sample: {sample!r}"
    import tempfile
    with tempfile.TemporaryDirectory() as td:
        clean_arc = os.path.join(td, "clean.tar.xz")
        dirty_arc = os.path.join(td, "dirty.tar.xz")
        for arc_path, payload in ((clean_arc, clean), (dirty_arc, b"ok\x00/Users/dev/secret\x00")):
            with tarfile.open(arc_path, "w:xz") as tf:
                ti = tarfile.TarInfo("bin/sample")
                ti.size = len(payload)
                tf.addfile(ti, io.BytesIO(payload))
        assert scan_tar_xz(clean_arc) == [], f"unexpected archive hits: {scan_tar_xz(clean_arc)}"
        arc_hits = scan_tar_xz(dirty_arc)
        assert arc_hits and arc_hits[0][0] == "bin/sample:macos_users_path", f"missed archive leak: {arc_hits}"
    print("PASS  check_binary_leaks self-test")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Verify zero local-path/private-IP/private-repo leaks in a binary or .tar.xz")
    ap.add_argument("binary", nargs="?", help="Path to binary or .tar.xz artifact to inspect")
    ap.add_argument("--tar-xz", action="store_true", help="Decompress and scan every file member inside a .tar.xz archive")
    ap.add_argument("--self-test", action="store_true", help="Run built-in leak scanner self-test")
    ap.add_argument(
        "--workspace-root",
        default="",
        help="Optional workspace root path to check as an additional forbidden token",
    )
    args = ap.parse_args()

    if args.self_test:
        return self_test()
    if not args.binary:
        ap.error("binary path is required unless --self-test is specified")

    if not os.path.isfile(args.binary):
        print(f"ERROR: Artifact file not found: {args.binary}", file=sys.stderr)
        return 2

    extra = []
    if args.workspace_root:
        ws = os.path.abspath(args.workspace_root)
        base = os.path.basename(ws.rstrip("/"))
        if base and base not in ("home-mate-gateway-linux", "home-mate", "hm-core", "workspace", "src", "app"):
            extra.append(base)
        extra.append(ws)

    hits = scan_tar_xz(args.binary, extra_forbidden=extra) if args.tar_xz else scan_file(args.binary, extra_forbidden=extra)
    if hits:
        print(
            f"FAIL  binary leak scan detected {len(hits)} hit(s) in {args.binary}:",
            file=sys.stderr,
        )
        for kind, sample in hits[:10]:
            print(f"  [{kind}] {sample[:160]}", file=sys.stderr)
        return 1
    label = "archive leak scan" if args.tar_xz else "binary leak scan"
    print(f"PASS  {label} clean: {args.binary}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
