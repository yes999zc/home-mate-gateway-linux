#!/bin/sh
# Home Mate 1-Command Non-Invasive Installer for Xiaomi AI Speaker Pro (LX06)
#
# Storage Scheme A (256 MB full on-device, 128 MB thin gateway, OR 128 MB standalone pure-ASR):
#   - Stock mtd4/mtd5 SquashFS partitions remain 100% untouched (zero brick risk).
#   - 256 MB full mode (default): auto-resolves & verifies latest Release assets
#     from yes999zc/home-mate-gateway-linux (including hm-kws-lx06.tar.xz + SHA256SUMS.txt),
#     uploads /data/hm/{hm-bundle.tar.xz, hm-bundle.sha256, init.sh, unxz, kws.url, kws.sha256},
#     and optionally pre-warms /tmp/hm-kws from the verified archive.
#     Pass --kws-url <URL> to override with a LAN HTTP server or custom mirror.
#   - 128 MB thin mode (--thin): uploads hm-lx06-thin.tar.xz -> /data/hm/hm-bundle.tar.xz (~606 KB),
#     writes /data/hm/thin-mode + optional /data/hm/core.addr & /data/hm/core.token, skips KWS.
#   - 128 MB standalone pure-ASR mode (--standalone-asr): uploads hm-bundle.tar.xz (~5.2 MiB),
#     writes /data/hm/standalone-asr, runs local hm-core --slim (HM_VOICE_EVENTS=0, energy VAD +
#     cloud ASR wake) + hm-gateway without hm-kws (~26-31 MiB RAM, no NAS required).
#   - Hooks /data/init.sh (open-xiaoai boot hook) -> /data/hm/init.sh
#
# Usage:
#   256 MB full on-device mode (zero-compile auto-download from latest Release):
#     ./deploy/lx06/install-lx06.sh --device-ip <LX06_IP> [--mirror-prefix <URL>] [--kws-url <URL>]
#   128 MB thin gateway mode (pairs with LAN Full Docker hm-core):
#     ./deploy/lx06/install-lx06.sh --thin --device-ip <LX06_IP> [--core-addr <LAN_CORE_IP:8932>] [--core-token <TOKEN>] [--device-id <ID>]
#   128 MB standalone pure-ASR mode (no NAS required; energy VAD + cloud ASR wake, no local KWS):
#     ./deploy/lx06/install-lx06.sh --standalone-asr --device-ip <LX06_IP> [--device-id <ID>]

set -eu

DEVICE_IP=""
KWS_URL=""
BUNDLE_DIR="build/lx06"
SSH_USER="root"
THIN_MODE=0
STANDALONE_ASR_MODE=0
CORE_ADDR=""
CORE_TOKEN=""
DEVICE_ID=""
RELEASE_REPO="yes999zc/home-mate-gateway-linux"
RELEASE_TAG="latest"
RELEASE_EXPLICIT=0
MIRROR_PREFIX=""
NO_DOWNLOAD=0
NO_PREWARM_KWS=0
RESOLVED_DOWNLOAD_BASE=""

usage() {
    cat <<EOF
Usage:
  256 MB on-device mode (auto-downloads & verifies latest Release by default):
    $0 --device-ip <LX06_IP> [--release latest|vX.Y.Z] [--mirror-prefix <URL>] [--kws-url <URL>] [--bundle-dir build/lx06]
  128 MB thin gateway mode (connects to LAN Full Docker hm-core):
    $0 --thin --device-ip <LX06_IP> [--core-addr <LAN_CORE_IP:8932>] [--core-token <TOKEN>] [--device-id <ID>] [--bundle-dir build/lx06]
  128 MB standalone pure-ASR mode (no NAS required; on-device hm-core --slim + hm-gateway, no local KWS):
    $0 --standalone-asr --device-ip <LX06_IP> [--device-id <ID>] [--bundle-dir build/lx06]

Options:
  --device-ip <IP>        IPv4 address of your Xiaomi AI Speaker Pro (LX06) with open-xiaoai SSH enabled
  --kws-url <URL>         (256 MB mode) Override KWS archive URL written to /data/hm/kws.url
                          (default: resolved Release URL for hm-kws-lx06.tar.xz)
  --release <TAG>         Release tag to download when artifacts are missing (default: latest)
  --repo <OWNER/REPO>     GitHub repository for prebuilt releases (default: yes999zc/home-mate-gateway-linux)
  --mirror-prefix <URL>   Optional GitHub download mirror prefix (e.g. https://ghfast.top/)
  --no-download           Offline mode: never download from GitHub; require local artifacts in --bundle-dir
  --no-prewarm-kws        (256 MB mode) Do not pre-seed /tmp/hm-kws during install; let init.sh fetch kws.url
  --thin                  Install 128 MB thin gateway bundle (hm-lx06-thin.tar.xz); skips local hm-core & hm-kws
  --standalone-asr        Install 128 MB standalone pure-ASR mode (hm-bundle.tar.xz, HM_VOICE_EVENTS=0, no local hm-kws, no NAS)
  --core-addr <IP:8932>   (--thin only) LAN Full Docker hm-core address (e.g. 192.168.1.50:8932; default: 127.0.0.1:8932 for SSH tunnel)
  --core-token <TOKEN>    (--thin only) Optional Core pairing/admin bearer token (written chmod 600 to /data/hm/core.token)
  --device-id <ID>        Optional stable device ID written to /data/hm/state/device-id (default: lx06)
  --bundle-dir <DIR>      Directory for staged/downloaded LX06 artifacts (default: build/lx06)

To uninstall cleanly and return to 100% stock XiaoAi:
  ssh root@<LX06_IP> 'rm -rf /data/hm /data/init.sh && reboot'
EOF
}

require_arg() {
    if [ "$2" -lt 2 ]; then
        echo "Error: $1 requires a value." >&2
        usage >&2
        exit 2
    fi
}

while [ $# -gt 0 ]; do
    case "$1" in
        --device-ip) require_arg "$1" "$#"; DEVICE_IP="$2"; shift 2 ;;
        --kws-url) require_arg "$1" "$#"; KWS_URL="$2"; shift 2 ;;
        --release) require_arg "$1" "$#"; RELEASE_TAG="$2"; RELEASE_EXPLICIT=1; shift 2 ;;
        --repo) require_arg "$1" "$#"; RELEASE_REPO="$2"; shift 2 ;;
        --mirror-prefix) require_arg "$1" "$#"; MIRROR_PREFIX="$2"; shift 2 ;;
        --no-download) NO_DOWNLOAD=1; shift ;;
        --no-prewarm-kws) NO_PREWARM_KWS=1; shift ;;
        --thin) THIN_MODE=1; shift ;;
        --standalone-asr) STANDALONE_ASR_MODE=1; shift ;;
        --core-addr) require_arg "$1" "$#"; CORE_ADDR="$2"; shift 2 ;;
        --core-token) require_arg "$1" "$#"; CORE_TOKEN="$2"; shift 2 ;;
        --device-id) require_arg "$1" "$#"; DEVICE_ID="$2"; shift 2 ;;
        --bundle-dir) require_arg "$1" "$#"; BUNDLE_DIR="$2"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

if [ "$THIN_MODE" = 1 ] && [ "$STANDALONE_ASR_MODE" = 1 ]; then
    echo "Error: --thin and --standalone-asr are mutually exclusive." >&2
    usage >&2
    exit 2
fi

if [ "$STANDALONE_ASR_MODE" = 1 ]; then
    if [ -n "$CORE_ADDR" ] || [ -n "$CORE_TOKEN" ] || [ -n "$KWS_URL" ]; then
        echo "Error: --standalone-asr runs hm-core locally without KWS and cannot be combined with --core-addr, --core-token, or --kws-url." >&2
        usage >&2
        exit 2
    fi
fi

if [ "$THIN_MODE" = 1 ] && [ -n "$KWS_URL" ]; then
    echo "Error: --thin does not run local KWS and cannot be combined with --kws-url." >&2
    usage >&2
    exit 2
fi

if [ -z "$DEVICE_IP" ]; then
    echo "Error: --device-ip is required." >&2
    usage >&2
    exit 2
fi

if [ "$THIN_MODE" = 0 ] && [ "$STANDALONE_ASR_MODE" = 0 ] && [ "$NO_DOWNLOAD" = 1 ] && [ -z "$KWS_URL" ]; then
    echo "Error: --no-download in 256 MB full mode requires --kws-url (cannot auto-resolve GitHub Release URL while offline)." >&2
    usage >&2
    exit 2
fi

sha256_of_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        echo "Error: neither sha256sum nor shasum found on host." >&2
        exit 1
    fi
}

apply_mirror() {
    url=$1
    if [ -z "$MIRROR_PREFIX" ]; then
        printf '%s\n' "$url"
        return 0
    fi
    prefix=$(printf '%s' "$MIRROR_PREFIX" | sed 's:/*$::')
    printf '%s/%s\n' "$prefix" "$url"
}

resolve_release_download_base() {
    if [ -n "$RESOLVED_DOWNLOAD_BASE" ]; then
        return 0
    fi
    if [ -n "${HM_LX06_RELEASE_BASE_URL:-}" ]; then
        RESOLVED_DOWNLOAD_BASE=$(printf '%s' "$HM_LX06_RELEASE_BASE_URL" | sed 's:/*$::')
        return 0
    fi
    if [ "$RELEASE_TAG" = "latest" ]; then
        latest_url="https://github.com/${RELEASE_REPO}/releases/latest"
        eff_url=$(curl -fsSL -o /dev/null -w '%{url_effective}' --connect-timeout 10 --max-time 30 "$latest_url") || {
            if [ -n "$MIRROR_PREFIX" ]; then
                echo "Error: --mirror-prefix was specified without --release, and resolving $latest_url directly failed (pass --release vX.Y.Z so assets download via --mirror-prefix, or --no-download with local artifacts)." >&2
            else
                echo "Error: failed to resolve latest release from $latest_url (pass --release vX.Y.Z or --no-download with local artifacts)." >&2
            fi
            exit 1
        }
        tag=$(printf '%s' "$eff_url" | sed -n 's:.*/tag/\([^/?#]*\).*:\1:p')
        case "$tag" in
            ''|*[!A-Za-z0-9._-]*)
                echo "Error: could not parse release tag from effective URL: $eff_url" >&2
                exit 1
                ;;
        esac
        RELEASE_TAG="$tag"
    else
        case "$RELEASE_TAG" in
            ''|*[!A-Za-z0-9._-]*)
                echo "Error: invalid --release tag '$RELEASE_TAG'." >&2
                exit 2
                ;;
        esac
    fi
    RESOLVED_DOWNLOAD_BASE="https://github.com/${RELEASE_REPO}/releases/download/${RELEASE_TAG}"
}

expected_sha_from_sums() {
    sums_file=$1
    target_name=$2
    awk -v name="$target_name" '
        NF >= 2 && ($2 == name || $2 == ("*" name)) { print tolower($1); found=1; exit }
        END { if (!found) exit 1 }
    ' "$sums_file"
}

verify_file_against_sums() {
    sums_file=$1
    target_name=$2
    target_path="$BUNDLE_DIR/$target_name"
    expected=$(expected_sha_from_sums "$sums_file" "$target_name") || {
        echo "Error: '$target_name' not listed in $sums_file." >&2
        exit 1
    }
    case "$expected" in
        *[!0-9a-f]*)
            echo "Error: invalid SHA-256 entry for '$target_name' in $sums_file." >&2
            exit 1
            ;;
    esac
    if [ "${#expected}" -ne 64 ]; then
        echo "Error: invalid SHA-256 length for '$target_name' in $sums_file." >&2
        exit 1
    fi
    actual=$(sha256_of_file "$target_path")
    if [ "$actual" != "$expected" ]; then
        echo "Error: SHA-256 mismatch for $target_path: expected $expected, got $actual." >&2
        rm -f "$target_path"
        exit 1
    fi
}

verify_sidecar_sha() {
    archive_name=$1
    sha_name=$2
    archive_path="$BUNDLE_DIR/$archive_name"
    sha_path="$BUNDLE_DIR/$sha_name"
    if [ -f "$archive_path" ] && [ -f "$sha_path" ]; then
        declared=$(tr -d '\r\n ' < "$sha_path" | tr 'A-F' 'a-f')
        actual=$(sha256_of_file "$archive_path")
        if [ "$actual" != "$declared" ]; then
            echo "Error: $archive_name SHA-256 ($actual) does not match $sha_name ($declared)." >&2
            exit 1
        fi
    fi
}

download_release_file() {
    fname=$1
    raw_url="${RESOLVED_DOWNLOAD_BASE}/${fname}"
    dl_url=$(apply_mirror "$raw_url")
    part_path="$BUNDLE_DIR/${fname}.part"
    echo "    downloading $fname <- $dl_url"
    curl -fsSL --connect-timeout 15 --max-time 180 -o "$part_path" "$dl_url" || {
        rm -f "$part_path"
        echo "Error: failed to download $dl_url" >&2
        exit 1
    }
    mv -f "$part_path" "$BUNDLE_DIR/$fname"
}

file_matches_sums() {
    sums_file=$1
    target_name=$2
    target_path="$BUNDLE_DIR/$target_name"
    [ -s "$target_path" ] || return 1
    expected=$(expected_sha_from_sums "$sums_file" "$target_name" 2>/dev/null) || return 1
    case "$expected" in
        *[!0-9a-f]*) return 1 ;;
    esac
    [ "${#expected}" -eq 64 ] || return 1
    actual=$(sha256_of_file "$target_path")
    [ "$actual" = "$expected" ]
}

ensure_release_artifacts() {
    # Primary artifacts are required in all modes; `unxz` is optional locally
    # (when offline or using a local pack without UNXZ_BIN, ensure_remote_unxz
    # falls back to the speaker's existing /data/hm/unxz or PATH).
    missing_primary=0
    for f in "$@"; do
        if [ ! -s "$BUNDLE_DIR/$f" ]; then
            missing_primary=1
            break
        fi
    done

    if [ "$NO_DOWNLOAD" = 1 ]; then
        if [ "$missing_primary" = 1 ]; then
            for f in "$@"; do
                if [ ! -s "$BUNDLE_DIR/$f" ]; then
                    echo "Error: missing local artifact '$BUNDLE_DIR/$f' (--no-download is set)." >&2
                    exit 1
                fi
            done
        fi
        return 0
    fi

    # If the user supplied an explicit custom --kws-url (or is in --thin /
    # --standalone-asr with all primary artifacts already staged locally) and
    # did NOT explicitly pass --release, trust the local staged bundle without
    # touching the network.
    use_release_sync=0
    if [ "$missing_primary" = 1 ] || [ "$RELEASE_EXPLICIT" = 1 ]; then
        use_release_sync=1
    elif [ "$THIN_MODE" = 0 ] && [ "$STANDALONE_ASR_MODE" = 0 ] && [ -z "$KWS_URL" ]; then
        # Default 256 MB mode resolves kws.url from the Release, so cached
        # artifacts MUST match that same Release's SHA256SUMS.txt (prevents
        # stale kws.sha256 paired with a newer Release kws.url).
        use_release_sync=1
    fi

    if [ "$use_release_sync" = 0 ]; then
        return 0
    fi

    mkdir -p "$BUNDLE_DIR"
    resolve_release_download_base
    echo "==> Syncing & verifying LX06 Release assets from $RESOLVED_DOWNLOAD_BASE ..."
    download_release_file "SHA256SUMS.txt"

    for f in "$@" unxz; do
        if ! file_matches_sums "$BUNDLE_DIR/SHA256SUMS.txt" "$f"; then
            download_release_file "$f"
        fi
        verify_file_against_sums "$BUNDLE_DIR/SHA256SUMS.txt" "$f"
    done
    [ ! -f "$BUNDLE_DIR/init.sh" ] || chmod +x "$BUNDLE_DIR/init.sh"
    [ ! -f "$BUNDLE_DIR/unxz" ] || chmod +x "$BUNDLE_DIR/unxz"
}

file_size_kb() {
    bytes=$(wc -c < "$1" | tr -d ' ')
    printf '%s\n' $(( (bytes + 1023) / 1024 ))
}

check_remote_data_space() {
    bundle_file=$1
    mode_label=$2
    need_kb=$(file_size_kb "$bundle_file")
    need_kb=$((need_kb + $(file_size_kb "$BUNDLE_DIR/init.sh") + 256))
    upload_unxz=0
    if [ -f "$BUNDLE_DIR/unxz" ]; then
        need_kb=$((need_kb + $(file_size_kb "$BUNDLE_DIR/unxz")))
        upload_unxz=1
    fi
    ssh "$SSH_USER@$DEVICE_IP" "NEED_KB=$need_kb UPLOAD_UNXZ=$upload_unxz MODE_LABEL=$mode_label sh -s" <<'REMOTE'
set -e
mkdir -p /data/hm/state /tmp/hm-voice-events
df -k /data /tmp
grep -E '^MemTotal:' /proc/meminfo || true
avail_kb=$(df -k /data | sed -n '$p' | awk '{if ($4 ~ /%/) print $3; else print $4}')
reclaim_kb=0
if [ -f /data/hm/hm-bundle.tar.xz ]; then
    b=$(wc -c < /data/hm/hm-bundle.tar.xz | tr -d ' ')
    reclaim_kb=$((reclaim_kb + (b + 1023) / 1024))
fi
if [ "$UPLOAD_UNXZ" = 1 ] && [ -f /data/hm/unxz ] && [ ! -L /data/hm/unxz ]; then
    u=$(wc -c < /data/hm/unxz | tr -d ' ')
    reclaim_kb=$((reclaim_kb + (u + 1023) / 1024))
fi
effective_kb=$((avail_kb + reclaim_kb))
if [ "$effective_kb" -lt "$NEED_KB" ]; then
    echo "Error: insufficient /data free space for $MODE_LABEL install: need ${NEED_KB} KiB (including 256 KiB UBIFS margin), available ${avail_kb} KiB + ${reclaim_kb} KiB reclaimable = ${effective_kb} KiB." >&2
    echo "Hint : Free space under /data (e.g. old logs/recordings) or install 128 MB thin mode (--thin, ~606 KiB bundle)." >&2
    exit 1
fi
REMOTE
}

ensure_remote_unxz() {
    if [ -f "$BUNDLE_DIR/unxz" ]; then
        scp -O "$BUNDLE_DIR/unxz" "$SSH_USER@$DEVICE_IP:/data/hm/unxz.tmp"
        ssh "$SSH_USER@$DEVICE_IP" 'chmod +x /data/hm/unxz.tmp && mv -f /data/hm/unxz.tmp /data/hm/unxz'
        return 0
    fi
    if ! ssh "$SSH_USER@$DEVICE_IP" '
        if [ -x /data/hm/unxz ]; then
            exit 0
        fi
        sys_unxz=$(command -v unxz 2>/dev/null || true)
        if [ -n "$sys_unxz" ] && [ -x "$sys_unxz" ]; then
            ln -sf "$sys_unxz" /data/hm/unxz
            exit 0
        fi
        exit 1
    '; then
        echo "Error: unxz not found in '$BUNDLE_DIR/unxz' or on $DEVICE_IP (/data/hm/unxz or PATH)." >&2
        echo "       Re-run ./tools/pack_lx06_bundle.sh with UNXZ_BIN=/path/to/aarch64-unxz." >&2
        exit 1
    fi
}

prewarm_remote_kws() {
    if [ "$NO_PREWARM_KWS" = 1 ] || [ ! -s "$BUNDLE_DIR/hm-kws-lx06.tar.xz" ]; then
        return 0
    fi
    verify_sidecar_sha "hm-kws-lx06.tar.xz" "kws.sha256"
    kws_digest=$(tr -d '\r\n ' < "$BUNDLE_DIR/kws.sha256" | tr 'A-F' 'a-f')
    if ! ssh "$SSH_USER@$DEVICE_IP" 'sh -s' <<'REMOTE'
set -e
avail_kb=$(df -k /tmp | sed -n '$p' | awk '{if ($4 ~ /%/) print $3; else print $4}')
[ "${avail_kb:-0}" -ge 40960 ]
REMOTE
    then
        echo "[WARN] Skipping /tmp/hm-kws pre-warm: less than 40 MiB free on /tmp; init.sh will fetch kws.url instead." >&2
        return 0
    fi
    echo "==> Pre-warming verified /tmp/hm-kws on $DEVICE_IP (zero flash write) ..."
    scp -O "$BUNDLE_DIR/hm-kws-lx06.tar.xz" "$SSH_USER@$DEVICE_IP:/tmp/hm-kws.download"
    ssh "$SSH_USER@$DEVICE_IP" "KWS_DIGEST=$kws_digest sh -s" <<'REMOTE'
set -e
archive=/tmp/hm-kws.download
stage=/tmp/hm-kws.part
dest=/tmp/hm-kws
trap 'rm -rf "$archive" "$stage"' EXIT
if [ "$(sha256sum "$archive" | cut -d ' ' -f 1)" != "$KWS_DIGEST" ]; then
    echo "Error: on-device SHA-256 verification failed for pre-warmed KWS archive." >&2
    exit 1
fi
rm -rf "$stage"
mkdir -p "$stage"
( /data/hm/unxz < "$archive" && touch "$stage/.unpacked" ) | tar -xf - -C "$stage"
rm -f "$archive"
[ -f "$stage/.unpacked" ] && [ -s "$stage/run.sh" ] && [ -s "$stage/hm-kws" ] && [ -s "$stage/ld-linux-aarch64.so.1" ]
printf '%s\n' "$KWS_DIGEST" > "$stage/.archive-sha256"
chmod +x "$stage/run.sh" "$stage/hm-kws" "$stage/ld-linux-aarch64.so.1"
for f in kw.txt kw.exit.json kw.tuning.json kw.bundle.json; do
    if [ -s "/data/hm/state/kws-persist/$f" ]; then
        cp "/data/hm/state/kws-persist/$f" "$stage/$f"
    fi
done
: > "$stage/.persist-restored"
rm -rf "$dest"
mv "$stage" "$dest"
REMOTE
}

probe_remote_kws_url() {
    if ! ssh "$SSH_USER@$DEVICE_IP" '
command -v curl >/dev/null 2>&1 || exit 1
[ -s /data/hm/kws.url ] || exit 1
url=$(tr -d "\r\n" < /data/hm/kws.url)
curl -fsSI --connect-timeout 5 --max-time 10 "$url" >/dev/null 2>&1 ||
    curl -fsSL --range 0-0 -o /dev/null --connect-timeout 5 --max-time 10 "$url" >/dev/null 2>&1
'
    then
        echo "[WARN] Speaker $DEVICE_IP could not reach kws.url directly: $KWS_URL" >&2
        echo "       If pre-warmed above, local KWS works immediately right now; after a speaker reboot," >&2
        echo "       ensure the speaker can reach kws.url (re-run with --mirror-prefix <URL> or a LAN --kws-url)." >&2
    fi
}

if [ "$THIN_MODE" = 1 ]; then
    ensure_release_artifacts hm-lx06-thin.tar.xz hm-lx06-thin.sha256 init.sh
    verify_sidecar_sha "hm-lx06-thin.tar.xz" "hm-lx06-thin.sha256"

    echo "==> [1/4] Checking /data & /tmp space and memory on $SSH_USER@$DEVICE_IP ..."
    check_remote_data_space "$BUNDLE_DIR/hm-lx06-thin.tar.xz" "thin"

    echo "==> [2/4] Uploading 128 MB thin gateway bundle to $SSH_USER@$DEVICE_IP:/data/hm/ ..."
    scp -O "$BUNDLE_DIR/hm-lx06-thin.tar.xz" "$SSH_USER@$DEVICE_IP:/data/hm/hm-bundle.tar.xz"
    scp -O "$BUNDLE_DIR/hm-lx06-thin.sha256" "$SSH_USER@$DEVICE_IP:/data/hm/hm-bundle.sha256"
    scp -O "$BUNDLE_DIR/init.sh" "$SSH_USER@$DEVICE_IP:/data/hm/"
    ensure_remote_unxz

    echo "==> [3/4] Writing thin-mode config and /data/init.sh boot hook ..."
    ssh "$SSH_USER@$DEVICE_IP" '
set -e
: > /data/hm/thin-mode
rm -f /data/hm/standalone-asr /data/hm/kws.url /data/hm/kws.sha256 /data/hm/state/models/silero_vad.onnx
chmod +x /data/hm/init.sh
[ -L /data/hm/unxz ] || chmod +x /data/hm/unxz
rm -rf /tmp/hm /tmp/hm-kws /tmp/hm-voice-events
cat << '\''HOOK'\'' > /data/init.sh
#!/bin/sh
exec /data/hm/init.sh "$@"
HOOK
chmod +x /data/init.sh
sync
'
    if [ -n "$CORE_ADDR" ]; then
        printf '%s\n' "$CORE_ADDR" | ssh "$SSH_USER@$DEVICE_IP" 'cat > /data/hm/core.addr && sync'
    else
        ssh "$SSH_USER@$DEVICE_IP" 'rm -f /data/hm/core.addr && sync'
    fi
    if [ -n "$CORE_TOKEN" ]; then
        printf '%s\n' "$CORE_TOKEN" | ssh "$SSH_USER@$DEVICE_IP" 'umask 077 && cat > /data/hm/core.token && chmod 600 /data/hm/core.token && sync'
    fi
    if [ -n "$DEVICE_ID" ]; then
        printf '%s\n' "$DEVICE_ID" | ssh "$SSH_USER@$DEVICE_IP" 'mkdir -p /data/hm/state && cat > /data/hm/state/device-id && sync'
    fi

    echo "==> [4/4] Starting Home Mate thin gateway supervisor on $DEVICE_IP ..."
    ssh "$SSH_USER@$DEVICE_IP" '
for p in $(ps | grep "/data/hm/init.sh" | grep -v grep | awk "{print \$1}"); do
    kill -9 "$p" 2>/dev/null || true
done
killall hm-gateway hm-core hm-kws 2>/dev/null || true
/data/hm/init.sh </dev/null >/dev/null 2>&1 &
sleep 10
ps | grep -E "hm-core|hm-gateway|hm-kws" | grep -v grep || true
'

    TARGET_CORE="${CORE_ADDR:-127.0.0.1:8932}"
    echo ""
    echo "✓ Home Mate LX06 128 MB Thin Gateway deployment complete!"
    echo "  Core target : $TARGET_CORE (run Full Docker hm-core on your LAN NAS/server, NOT --slim)"
    if [ -z "$CORE_ADDR" ]; then
        echo "  Note        : No --core-addr set; cleared /data/hm/core.addr so gateway defaults to 127.0.0.1:8932 (SSH reverse tunnel)."
    fi
    echo "  10-Min Beginner Guide: https://harness.fan/#quickstart"
    exit 0
fi

if [ "$STANDALONE_ASR_MODE" = 1 ]; then
    ensure_release_artifacts hm-bundle.tar.xz hm-bundle.sha256 init.sh
    verify_sidecar_sha "hm-bundle.tar.xz" "hm-bundle.sha256"

    echo "==> [1/4] Checking /data & /tmp space and memory on $SSH_USER@$DEVICE_IP ..."
    check_remote_data_space "$BUNDLE_DIR/hm-bundle.tar.xz" "standalone-asr"

    echo "==> [2/4] Uploading 128 MB standalone pure-ASR bundle to $SSH_USER@$DEVICE_IP:/data/hm/ ..."
    scp -O \
        "$BUNDLE_DIR/hm-bundle.tar.xz" \
        "$BUNDLE_DIR/hm-bundle.sha256" \
        "$BUNDLE_DIR/init.sh" \
        "$SSH_USER@$DEVICE_IP:/data/hm/"
    ensure_remote_unxz

    echo "==> [3/4] Writing standalone-asr config and /data/init.sh boot hook ..."
    ssh "$SSH_USER@$DEVICE_IP" '
set -e
: > /data/hm/standalone-asr
rm -f /data/hm/thin-mode /data/hm/core.addr /data/hm/core.token /data/hm/kws.url /data/hm/kws.sha256 /data/hm/state/models/silero_vad.onnx
chmod +x /data/hm/init.sh
[ -L /data/hm/unxz ] || chmod +x /data/hm/unxz
rm -rf /tmp/hm /tmp/hm-kws /tmp/hm-voice-events
cat << '\''HOOK'\'' > /data/init.sh
#!/bin/sh
exec /data/hm/init.sh "$@"
HOOK
chmod +x /data/init.sh
sync
'
    if [ -n "$DEVICE_ID" ]; then
        printf '%s\n' "$DEVICE_ID" | ssh "$SSH_USER@$DEVICE_IP" 'mkdir -p /data/hm/state && cat > /data/hm/state/device-id && sync'
    fi

    echo "==> [4/4] Starting Home Mate standalone pure-ASR supervisor on $DEVICE_IP ..."
    ssh "$SSH_USER@$DEVICE_IP" '
for p in $(ps | grep "/data/hm/init.sh" | grep -v grep | awk "{print \$1}"); do
    kill -9 "$p" 2>/dev/null || true
done
killall hm-gateway hm-core hm-kws 2>/dev/null || true
/data/hm/init.sh </dev/null >/dev/null 2>&1 &
sleep 12
ps | grep -E "hm-core|hm-gateway|hm-kws" | grep -v grep || true
'

    echo ""
    echo "✓ Home Mate LX06 128 MB Standalone Pure-ASR deployment complete!"
    echo "  Web Console : http://$DEVICE_IP:8930  (runs directly on the speaker, no NAS required)"
    echo "  Mode Notes  : Local hm-kws is disabled (saves ~50-68 MiB RAM); wake runs via energy VAD + cloud ASR."
    echo "                Voice event journaling is disabled (HM_VOICE_EVENTS=0) to protect 58 MB /tmp."
    echo "  10-Min Beginner Guide: https://harness.fan/#quickstart"
    exit 0
fi

# 256 MB full on-device mode: auto-download & verify Release assets if missing/stale
if [ "$NO_PREWARM_KWS" = 0 ] && [ "$NO_DOWNLOAD" = 0 ] && [ -z "$KWS_URL" ]; then
    ensure_release_artifacts hm-bundle.tar.xz hm-bundle.sha256 hm-kws-lx06.tar.xz kws.sha256 init.sh
else
    ensure_release_artifacts hm-bundle.tar.xz hm-bundle.sha256 kws.sha256 init.sh
fi
verify_sidecar_sha "hm-bundle.tar.xz" "hm-bundle.sha256"

if [ -z "$KWS_URL" ]; then
    resolve_release_download_base
    KWS_URL=$(apply_mirror "${RESOLVED_DOWNLOAD_BASE}/hm-kws-lx06.tar.xz")
fi

echo "==> [1/4] Checking /data free space on $SSH_USER@$DEVICE_IP ..."
check_remote_data_space "$BUNDLE_DIR/hm-bundle.tar.xz" "full"

echo "==> [2/4] Uploading Scheme A bundle artifacts to $SSH_USER@$DEVICE_IP:/data/hm/ ..."
scp -O \
    "$BUNDLE_DIR/hm-bundle.tar.xz" \
    "$BUNDLE_DIR/hm-bundle.sha256" \
    "$BUNDLE_DIR/kws.sha256" \
    "$BUNDLE_DIR/init.sh" \
    "$SSH_USER@$DEVICE_IP:/data/hm/"
ensure_remote_unxz

echo "==> [3/4] Writing kws.url and /data/init.sh boot hook ..."
printf '%s\n' "$KWS_URL" | ssh "$SSH_USER@$DEVICE_IP" 'cat > /data/hm/kws.url && sync'
ssh "$SSH_USER@$DEVICE_IP" '
set -e
rm -f /data/hm/thin-mode /data/hm/standalone-asr /data/hm/core.addr /data/hm/core.token
chmod +x /data/hm/init.sh
[ -L /data/hm/unxz ] || chmod +x /data/hm/unxz
rm -rf /tmp/hm
cat << '\''HOOK'\'' > /data/init.sh
#!/bin/sh
exec /data/hm/init.sh "$@"
HOOK
chmod +x /data/init.sh
sync
'
if [ -n "$DEVICE_ID" ]; then
    printf '%s\n' "$DEVICE_ID" | ssh "$SSH_USER@$DEVICE_IP" 'mkdir -p /data/hm/state && cat > /data/hm/state/device-id && sync'
fi

prewarm_remote_kws
probe_remote_kws_url

echo "==> [4/4] Starting Home Mate supervisor on $DEVICE_IP ..."
ssh "$SSH_USER@$DEVICE_IP" '
for p in $(ps | grep "/data/hm/init.sh" | grep -v grep | awk "{print \$1}"); do
    kill -9 "$p" 2>/dev/null || true
done
killall hm-gateway hm-core hm-kws 2>/dev/null || true
/data/hm/init.sh </dev/null >/dev/null 2>&1 &
sleep 14
ps | grep -E "hm-core|hm-gateway|hm-kws" | grep -v grep || true
'

echo ""
echo "✓ Home Mate LX06 deployment complete!"
echo "  Web Console: http://$DEVICE_IP:8930"
echo "  KWS URL    : $KWS_URL"
echo "  KWS readback (/api/v0/mode, devices[].kws): state running, detail kws_gain=2.50;"
echo "            a WARNING in detail = stale hm-kws packed at unity gain -> repack it from this tree"
echo "  10-Min Beginner Guide: https://harness.fan/#quickstart"
