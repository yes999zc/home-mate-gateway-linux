<div align="center">
  <h1>Home Mate Linux Device Gateway</h1>
  <p>
    <strong>Unified Feature-Gated Rust Hardware Voice Gateway for Embedded Linux Smart Speakers</strong>
  </p>
  <p>
    <em>Consolidates Echo Dot 2 (<code>board-dot2</code>) and Xiaomi AI Speaker Pro LX06 (<code>board-lx06</code>, adaptive 256 MB on-speaker / 128 MB thin mode) into one clean Rust hardware gateway over Northbound Protocol v2.</em>
  </p>
  <p>
    <a href="README.md"><strong>English</strong></a> ·
    <a href="README.zh-CN.md">简体中文</a> ·
    <a href="https://harness.fan">Official Website (harness.fan)</a>
  </p>
  <p>
    <img src="https://img.shields.io/badge/Gateway-Rust_(musl_static)-DEA584?style=flat-square&logo=rust&logoColor=white" alt="Rust Gateway" />
    <img src="https://img.shields.io/badge/Targets-Dot2_%7C_LX06--256M_%7C_LX06--128M-2563EB?style=flat-square" alt="Targets" />
    <img src="https://img.shields.io/badge/Protocol-Northbound_v0%2Fv2-16A34A?style=flat-square" alt="Northbound Protocol" />
    <img src="https://img.shields.io/badge/License-AGPL--3.0--only_%2B_Commercial-0F766E?style=flat-square" alt="License" />
  </p>
</div>

> [!NOTE]
> **Unified Repository Announcement**: This repository officially merges and supersedes the earlier separate `home-mate-gateway-dot2` and `home-mate-gateway-lx06` repositories. All Echo Dot 2 and Xiaomi LX06 (256 MB & 128 MB) builds, acoustic fixes, and AI deployment scripts now live here.

---

## Ecosystem & Architecture Boundary

<p align="center">
  <img src="docs/assets/architecture-v3-en-light.png" alt="Home Mate Unified 4-Repo Architecture" width="100%" />
</p>

This repository is the **Linux Embedded Multi-Board Hardware Gateway** in the unified 4-repository **Home Mate** ecosystem:

| Repository | Latest | Role | Connection |
| :--- | :--- | :--- | :--- |
| **[`yes999zc/home-mate`](https://github.com/yes999zc/home-mate)** | [`v0.7.0`](https://github.com/yes999zc/home-mate/releases/tag/v0.7.0) | Sovereign Edge Brain (`hm-core`, full & `--slim` builds) + Vue 3 Web Console + `DisplayImage` API + Master Brain Agent delegation + Docker/NAS | Listens on Northbound v2 TCP `:8932` (loopback on device, or private LAN in Docker/NAS mode) |
| **`yes999zc/home-mate-gateway-linux`** *(this repo)* | [`v0.3.2`](https://github.com/yes999zc/home-mate-gateway-linux/releases/tag/v0.3.2) | Unified Linux multi-board hardware voice gateway (Echo Dot 2 & Xiaomi LX06) | Owns ALSA capture/playback, multi-mic SpeexDSP AEC, dual-output STFT-ERB RES, local KWS sidecar (`wake_dur_ms` oneshot + local exit), LED rings, buttons, and non-invasive supervisors |
| **[`yes999zc/home-mate-gateway-esp32`](https://github.com/yes999zc/home-mate-gateway-esp32)** | [`v0.2.0`](https://github.com/yes999zc/home-mate-gateway-esp32/releases/tag/v0.2.0) | Clean ESP-IDF 6.1 multi-board ESP32-S3 gateway (CHD 3.5" paper-and-ink full-duplex S2S + `DisplayImage`, CubeBox 1.54", Headless) | Auto-discovers Core over UDP `:8933` and connects to TCP `:8932` |
| **[`yes999zc/home-mate-gateway-android`](https://github.com/yes999zc/home-mate-gateway-android)** | [`v2.6.3`](https://github.com/yes999zc/home-mate-gateway-android/releases/tag/v2.6.3) | Universal adaptive Android APK client & voice gateway (with **Xiao Rui Desktop Pet** & **zero-compile Phicomm R1 Installer**) | Connects smart displays, 4-inch 86 wall panels, tablets, phones & Phicomm R1 over LAN/Tailscale |

**Strict Hardware & Acoustic Isolation**:
- `hm-core` never embeds board drivers; Linux speakers live behind the `Hardware` trait, `DeviceProfile`, and Cargo board feature flags (`board-dot2`, `board-lx06`) with zero cross-board binary bloat.
- **Per-family KWS isolation & `config_apply_v2`**: Hardware families are isolated cleanly so tuning one room never breaks another — **LX06** (`0.20 / 2.50`) and **Android** (`0.22 / 3.00`) carry dedicated hardware-class defaults, while **Dot2** ships with code/sidecar default `0.25 / 3.00` (and calibrated Dot2 field baseline `0.32 / 2.50`). Runtime KWS/EQ/LED/acoustics updates flow over Northbound **`config_apply_v2`** with deferred KWS reload receipts (`Persisted` -> `Active` only after `hm-kws` reports `ready`, 20 s monotonic timeout). Physical unit acoustics (volume cap, mix levels, VAD thresholds) are calibrated per unit and never copied across devices.
- **Sidecar VAD block alignment & media-only duck (`v0.3.0` · G2)**: the `audio_chunk.vad_speech` flag is latched once per 80 ms block at a fixed point BEFORE the block reaches `hm-kws`, with a sidecar generation that marks every spawn/exit/restart as one `None` boundary block — the same speech edge can no longer land on different chunks depending on sidecar timing, and a restart cannot stitch a stale decision across the boundary (core falls back for exactly that block; the wire contract is unchanged). The acoustics block gains an optional `media_duck_db` (0 > dB >= -60): when configured AND a voice (TTS) stream overlaps a media stream, the mixer attenuates ONLY the media path by that factor — voice samples are never multiplied by the duck (bit-exact TTS, contract-tested), and media playing alone plays at full level. Unconfigured (`None`, the default for every existing unit) leaves the mixer arithmetic untouched.
- **LX06 360° Ring Wake Fix (`v0.3.0` · Issue #95)**: on the 6-mic LX06 array the high band (> 1.4 kHz) now follows the strongest perimeter microphone after AEC (+2.5 dB hysteresis, 240 ms dwell, 10 ms cross-fade) instead of one fixed mic, which removes the acoustic shadow behind it; the KWS sidecar takes a soft-limited `--kws-gain` (`2.5` on LX06; Dot2 stays at `1.0`, a bit-exact passthrough proven sample by sample against the previous mixer). A stale `hm-kws` can no longer restart-loop the spotter: both launchers ask `hm-kws --version` first, the packers refuse a driver that does not match `kws/driver.c`, and the applied gain travels north as `kws_report.kws_gain` (shown in `devices[].kws.detail`).
- **Music-Playback Wake & Exit Hardening (`v0.2.1` · Issue #13 RC-1..RC-4) + Full-Duplex STFT-ERB RES**:
  - **RC-1 (`lx06.rs`)**: Fixed LX06 reference/mic channel alignment to preserve near-end high-band speech consonants and sibilants during music playback.
  - **RC-2 (`aec/res.rs`, `capture.rs`)**: Single-FFT dual-output **STFT-ERB Residual Echo Suppressor (RES)** now runs during **half-duplex music playback** as well (`~24 dB` extra residual music/reverb/harmonic suppression fed to `hm-kws` & Silero VAD without clipping near-end wake words or musical noise), while cleanly preserving OLA tail across half-to-full mode transitions.
  - **RC-3 (`aec/mod.rs`, `capture.rs`)**: Runtime silent-reference watchdog for `direct_clean_ref` boards requiring consecutive silent-ref blocks before declaring reference drop so brief musical pauses do not falsely degrade AEC.
  - **RC-4 (`kws.rs`, `role.rs`)**: Immediate local retreat (`退下吧` / `停止播放`) during media-only playback (`!voice && music`) plus peak-hold `linear_post_db - ref_hold_db` margin gating during voice TTS.
  - **Full-Duplex S2S (`capability = "full"`)**: On both **Echo Dot 2** and **Xiaomi LX06 256 MB** (`60–71 dB` total ERLE, `-74..-78.5 dBFS` residual echo, continuous `echo_gated = false` during healthy playback, fail-closed `echo_gated = true` on reference degradation; boot default remains `"half"`).

---

## Supported Device Targets (3 Adaptive Deployment Modes)

Before deploying to a Xiaomi AI Speaker Pro (`LX06`), always run `free -m` or `grep ^MemTotal /proc/meminfo` over SSH first — Xiaomi shipped **both 256 MB and 128 MB RAM hardware batches** under the same `LX06` model name.

| Target | Board / RAM | Architecture & Cargo Feature | Runtime Topology | Core Location & Link |
| :--- | :--- | :--- | :--- | :--- |
| **1. Amazon Echo Dot 2 (`dot2`)** | Echo Dot 2 (`AEOBC` / `RS03QR`), 512 MB RAM | `armv7-unknown-linux-musleabihf`<br/>`board-dot2` *(default)* + `clock32` | Full on-device sovereign runtime: Full `hm-core` + `hm-gateway` + local `hm-kws` (code default `0.25/3.00`; calibrated Dot2 baseline `0.32/2.50`), 7-mic + ch8 loopback AEC, 12-LED IS31FL3236 ring, A/B slot OTA | **On-device** full `hm-core` over loopback `127.0.0.1:8932` |
| **2. Xiaomi AI Speaker Pro `LX06` 256 MB (`lx06-256m`, Verified)** | `LX06` (`MemTotal >= 180,000 kB`, ~241 MiB RAM, `/tmp` ~120 MiB) | `aarch64-unknown-linux-musl`<br/>`--no-default-features --features board-lx06` | Full on-device dual-wake runtime: `hm-core --slim` + `hm-gateway` + `hm-kws` (`0.20/2.50`, `gateway_vad`, KWS input gain `2.5` through 360° ring high-band fusion — Issue #95), Storage Scheme A (`/data` -> `/tmp`, zero SquashFS edits), coexists with stock XiaoAi | **On-device** `hm-core --slim` over loopback `127.0.0.1:8932` |
| **3A. Xiaomi `LX06` 128 MB Thin Gateway *(Experimental · w/ NAS)*** | `LX06` 128 MB batch (`MemTotal < 180,000 kB`, ~118 MB RAM, `/tmp` ~59 MiB) | `aarch64-unknown-linux-musl`<br/>`--no-default-features --features board-lx06` | Experimental gateway-only thin client: `hm-lx06-thin.tar.xz` (~607 KB compressed), no local `hm-core` or `hm-kws`, zero SquashFS edits *(not yet verified on physical 128 MB hardware)* | **LAN NAS / Server running Full Docker `hm-core`** (with Silero VAD, direct LAN `:8932` or SSH tunnel) |
| **3B. Xiaomi `LX06` 128 MB Standalone Pure-ASR *(Experimental · Not Recommended)*** | `LX06` 128 MB batch (`MemTotal < 180,000 kB`, no NAS/server) | `aarch64-unknown-linux-musl`<br/>`--no-default-features --features board-lx06` | Experimental on-device pure-ASR: `hm-core --slim` (`HM_VOICE_EVENTS=0`) + `hm-gateway`, **skips `hm-kws`**; RAM is extremely tight (~51 MiB free after stock XiaoAi) — prone to high load & poor wake | **On-device** `hm-core --slim` over loopback `127.0.0.1:8932` *(experimental only)* |

> **Other Xiaomi non-Pro models**: Only **LX06 (Xiaomi AI Speaker Pro)** is built-in and verified. See [Porting a New Linux Speaker](#porting-a-new-linux-speaker) for community ports.

---

## Target-by-Target Deployment Guide

### Target 1: Amazon Echo Dot 2 (`dot2` · Advanced / Developer Track)

- **Prerequisites (From Stock to `emOS`)**:
  1. On macOS or Linux, install `uv` (`curl -LsSf https://astral.sh/uv/install.sh | sh`), then unlock Bootrom over a Micro-USB data cable via **[`yes999zc/firebreak`](https://github.com/yes999zc/firebreak)** (`uvx firebreak@latest`, based on `amonet`) and keep your stock `p10` backup (do NOT update stock firmware via the Alexa App first).
  2. Flash upstream **`emOS`** from **[`wilbowes/EchoMuse`](https://github.com/wilbowes/EchoMuse)** ([`emos/`](https://github.com/wilbowes/EchoMuse/tree/main/emos) directory, `emos-v0.10+`) around your device's own kernel/DTB (you can return to TWRP anytime via `/init recovery`), then run **`em-wifi`** on the USB serial console (`/dev/cu.usbmodem*` or `/dev/ttyACM*`) until `ID=emos` is online.
- **Audio & Peripherals**: 9ch `S24_3LE` 16 kHz capture (7 mics + ch8 hardware loopback reference), SpeexDSP MIMO AEC, 12× IS31FL3236 RGB ring, hardware buttons, local Sherpa-ONNX KWS sidecar (code default `0.25 / 3.00`; calibrated Dot2 field baseline `0.32 / 2.50`).
- **Build & Provision**:
  ```bash
  ./tools/build_firmware.sh
  ```
  Produces a static `armv7-unknown-linux-musleabihf` binary linked with `rust-lld` + Rust's musl `mallocng`, verified by `tools/elf_assert.py` and the 16 MiB OTA `tools/size_gate.py`. Then follow **[`yes999zc/home-mate` Echo Dot 2 Section 3.6](https://github.com/yes999zc/home-mate/blob/main/README.md#36-amazon-echo-dot-2-2nd-gen--advanced)** to self-sign `home-mate-release.tar`, generate the bootstrap seed (`build_bootstrap.py`), and provision via `./tools/hm-provision.sh`.

### Target 2: Xiaomi AI Speaker Pro `LX06` — 256 MB RAM (`lx06-256m`)

- **Prerequisites**:
  - **Black cylinder LX06 only** (verify `LX06` on the bottom label; not white L05C/L09A), with port-22 Root SSH unlocked via [idootop/open-xiaoai](https://github.com/idootop/open-xiaoai) (**note**: unlocking Root SSH on LX06 typically requires opening the chassis and using a **USB-TTL UART cable**).
  - Verify `MemTotal >= 180,000 kB` and `>= 6.0 MiB` free on `/data` (`df -h /data`) over SSH.
  - **Host OS**: `install-lx06.sh` is a POSIX shell script — run natively on macOS/Linux, or inside **WSL / Git Bash on Windows**.
- **Non-Invasive Storage Scheme A**: Stock `mtd4` / `mtd5` SquashFS partitions are **never touched** (zero brick risk; uninstall anytime with `rm -rf /data/hm /data/init.sh && reboot`).
- **Zero-Compile 1-Command Install (Recommended — Auto-Downloads & Verifies Prebuilt Release + KWS)**:
  ```bash
  # Downloads & verifies hm-bundle.tar.xz, hm-kws-lx06.tar.xz, init.sh, unxz & SHA256SUMS.txt
  # from the latest GitHub Release automatically (no Rust build or manual HTTP server needed):
  ./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10

  # Optional: add a GitHub download mirror prefix in mainland China:
  ./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10 --mirror-prefix https://ghfast.top/

  # Optional offline / LAN override (or after local `./tools/pack_lx06_bundle.sh` build):
  # python3 -m http.server 18089 --directory build/lx06
  # ./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10 --no-download --kws-url http://192.168.1.50:18089/hm-kws-lx06.tar.xz
  ```
- **Post-Install Setup & Mode Switching**: Open `http://192.168.1.10:8930` and configure LLM / ASR / TTS following [Core README Section 3.9](https://github.com/yes999zc/home-mate/blob/main/README.md#39-first-time-console-setup-llm-asr-tts-s2s-full-duplex--wake-word). Long-press the Play/Pause button for 1.5 s (`lx06-switch-watch`) to toggle between dual-wake (`homemate`) and pinned stock XiaoAi (`xiaoai-pinned`).

### Target 3: Xiaomi AI Speaker Pro `LX06` — 128 MB RAM (Experimental: Thin Gateway w/ NAS or Standalone Pure-ASR)

> [!WARNING]
> **Experimental / Unverified on 128 MB Hardware — Please Lower Expectations**:
> The maintainer only owns and hardware-tests the **256 MB LX06 batch**; all **128 MB modes below are currently Experimental and have NOT been stress-tested on physical 128 MB hardware**. Stock XiaoAi already leaves only ~51 MiB of available RAM on 128 MB units, and community 128 MB testers have reported **severe lag, high CPU load, memory pressure, and degraded wake reliability (even for stock "XiaoAi")** when running alongside native XiaoAi:
> - **Option 3B (`--standalone-asr`, No NAS) is NOT recommended for daily use**: unpacking `hm-core` (~13.6 MiB) into RAM-backed `/tmp` plus runtime memory squeezes page cache to near zero and triggers flash paging/stutter.
> - **Option 3A (`--thin` + NAS)** has a much smaller RAM footprint, but `hm-gateway` still runs continuous capture/AEC alongside stock `mipns-xiaomi` without local KWS, so responsiveness and wake reliability are still noticeably below 256 MB.
> - **Honest recommendation**: For smooth LX06 dual-wake, use the **256 MB batch**; if you have a 128 MB unit and want reliable daily use without tuning, a **repurposed Android phone/tablet/86 panel + NAS Docker Core** is a much better fit. You can always return a 128 MB LX06 to 100% stock via `rm -rf /data/hm /data/init.sh && reboot`.

> **Community Credit**: Huge thanks to **[@jiantongzh](https://github.com/jiantongzh)** for hardware-validating the 128 MB LX06 batch (`MemTotal ≈ 118,760 kB`, `/tmp tmpfs ≈ 59 MB`) and contributing the initial Thin Mode design!
> **Zero-Compile Prebuilt Assets**: Starting with `v0.0.54`, GitHub Releases ships both prebuilt archives (`hm-lx06-thin.tar.xz` ~607 KB, `hm-bundle.tar.xz` ~5.0 MiB, `init.sh`, `unxz`, and `SHA256SUMS.txt`) so you can install directly without a Rust cross-compile toolchain.

#### Option 3A (Experimental, with NAS / Server): 128 MB Thin Gateway (`--thin`) + LAN Full Docker `hm-core`
Runs only `hm-gateway` on the speaker (skipping `hm-core` and `hm-kws`), paired with **Full Docker `hm-core`** (with in-process Silero neural VAD — never `--slim`) on your LAN NAS/server:

```bash
# 1. Start standard FULL Docker hm-core on your NAS/server (HM_GATEWAY_ALLOW_LAN=1; pair token at :8930)
git clone https://github.com/yes999zc/home-mate.git && cd home-mate && mkdir -p ./data && sudo chown -R 1000:1001 ./data && docker compose up -d

# 2. Download prebuilt v0.3.2 thin assets (macOS/Linux; use WSL or Git Bash on Windows) & install
git clone https://github.com/yes999zc/home-mate-gateway-linux.git && cd home-mate-gateway-linux
mkdir -p build/lx06
for f in hm-lx06-thin.tar.xz hm-lx06-thin.sha256 init.sh unxz SHA256SUMS.txt; do
  curl -fL "https://github.com/yes999zc/home-mate-gateway-linux/releases/download/v0.3.2/$f" -o "build/lx06/$f"
done
(cd build/lx06 && grep -E 'hm-lx06-thin|init\.sh|unxz' SHA256SUMS.txt | shasum -a 256 -c -)
chmod +x build/lx06/init.sh build/lx06/unxz
./deploy/lx06/install-lx06.sh \
  --thin \
  --device-ip 192.168.1.10 \
  --core-addr 192.168.1.50:8932 \
  --device-id lx06-livingroom \
  --core-token "<TOKEN>"
```
*(Even with `--allow-lan-core`, `hm-gateway` strictly permits only loopback + RFC 1918 + Tailscale `100.64/10` + IPv6 ULA `fc00::/7` — public IPs are always rejected. `--core-token` is stored `chmod 600` in `/data/hm/core.token` and injected via `HM_CORE_AUTH_TOKEN`. Omit `--core-addr` for SSH reverse tunnel `127.0.0.1:8932`. Note: 128 MB modes skip local KWS, so you must configure ASR in `:8930` before wake works.)*

#### Option 3B (Experimental · Not Recommended for Daily Use): 128 MB On-Device Pure-ASR (`--standalone-asr`)
Kept strictly for experimentation when no NAS/server is available: skips local `hm-kws` and runs **`hm-core --slim` (`HM_VOICE_EVENTS=0`) + `hm-gateway` + `:8930` Web Console** on the speaker (needs `>= 5.5 MiB` free on `/data`). Because `/tmp` is RAM-backed and stock XiaoAi leaves only ~51 MiB available, real 128 MB units frequently suffer memory pressure, high load, and poor wake reliability — **do not expect smooth daily operation**:

```bash
# 1. Download prebuilt v0.3.2 main bundle (or build via ./tools/pack_lx06_bundle.sh --standalone-asr)
git clone https://github.com/yes999zc/home-mate-gateway-linux.git && cd home-mate-gateway-linux
mkdir -p build/lx06
for f in hm-bundle.tar.xz hm-bundle.sha256 init.sh unxz SHA256SUMS.txt; do
  curl -fL "https://github.com/yes999zc/home-mate-gateway-linux/releases/download/v0.3.2/$f" -o "build/lx06/$f"
done
(cd build/lx06 && grep -E 'hm-bundle|init\.sh|unxz' SHA256SUMS.txt | shasum -a 256 -c -)
chmod +x build/lx06/init.sh build/lx06/unxz

# 2. Install onto 128 MB LX06 (zero NAS required; open http://192.168.1.10:8930 when done)
./deploy/lx06/install-lx06.sh \
  --standalone-asr \
  --device-ip 192.168.1.10 \
  --device-id lx06-standalone
```

#### Honest Trade-offs of Both 128 MB Modes
1. **Option 3A (Thin Gateway + NAS)**: Depends on LAN NAS & Wi-Fi and lacks on-device KWS, but gets full server-side **Silero neural VAD** (accurate noise rejection) and ~50 MiB free speaker RAM.
2. **Option 3B (Standalone Pure-ASR, No NAS)**: 100% self-contained on the speaker with zero NAS required; because `hm-kws` is omitted and `--slim` falls back to **energy VAD + cloud ASR wake (`proactive_asr_wake`)**, trade-offs are: (a) louder background TV/noise can trigger extra cloud ASR calls, (b) wake latency is ~0.5–1.5 s slower than local KWS, and (c) no local wake/exit words or reliable mid-music voice barge-in (control playback via button, Web console, or Android app; power users can optionally ask their AI coding agent to customize `lx06_vendor.rs` as noted in Prompt B below to interrupt playback by saying "XiaoAi TongXue").
3. **Default Auto-Selection**: `deploy/lx06/init.sh` defaults to safe Thin Mode (3A) whenever `MemTotal < 180000` kB; Standalone Pure-ASR (3B) is explicitly enabled via `/data/hm/standalone-asr` (`--standalone-asr`) or `HM_STANDALONE_ASR=1`.

---

## Copy-Paste AI Assistant Deployment Prompts

### Prompt A — Xiaomi AI Speaker Pro (`LX06`, Adaptive 256 MB / 128 MB 3-Mode)
```text
Help me deploy Home Mate onto my Xiaomi AI Speaker Pro (LX06) at 192.168.1.10 (root SSH already enabled via open-xiaoai). My LAN NAS/server is at 192.168.1.50 (if I don't have a NAS, use 128 MB Standalone Pure-ASR mode instead).

Follow these strict safety and architecture rules:
1. NEVER modify stock SquashFS partitions (mtd4 / mtd5). Use only non-invasive Storage Scheme A under /data/hm and /data/init.sh.
2. First SSH into root@192.168.1.10 and inspect `free -m`, `grep ^MemTotal /proc/meminfo`, and `df -h /data /tmp`:
   - If MemTotal >= 180000 kB (256 MB batch -> Target 2 On-Speaker Dual-Wake):
     a) Confirm /data has >= 6 MiB free, then run `./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10` (auto-downloads & verifies prebuilt `hm-bundle.tar.xz` + `hm-kws-lx06.tar.xz` + `SHA256SUMS.txt` from the latest Release; add `--mirror-prefix <URL>` if needed, or pass `--kws-url http://192.168.1.50:18089/hm-kws-lx06.tar.xz` for offline LAN hosting).
     b) Verify `hm-core`, `hm-gateway`, and `hm-kws` are running, `http://192.168.1.10:8930` loads HTTP 200, and `/api/v0/mode` shows LX06 KWS `0.20 / 2.50`.
   - If MemTotal < 180000 kB (128 MB batch):
     * [Preferred w/ NAS -> Option 3A Thin Gateway]:
       a) Deploy standard FULL Docker `hm-core` from `https://github.com/yes999zc/home-mate` on 192.168.1.50 (`mkdir -p ./data && sudo chown -R 1000:1001 ./data && docker compose up -d`, `HM_GATEWAY_ALLOW_LAN=1`, paired admin token). NEVER use `--slim` on the NAS!
       b) Download prebuilt `hm-lx06-thin.tar.xz`, `hm-lx06-thin.sha256`, `init.sh`, and `unxz` from `yes999zc/home-mate-gateway-linux` Release `v0.3.2+` into `build/lx06/` (no Rust build needed), and install with `./deploy/lx06/install-lx06.sh --thin --device-ip 192.168.1.10 --core-addr 192.168.1.50:8932 --core-token "<TOKEN>"`.
       c) Verify ONLY `hm-gateway` runs on the speaker and it appears online at `http://192.168.1.50:8930`.
     * [No-NAS Trial -> Option 3B Standalone Pure-ASR]:
       a) Confirm `/data` has >= 5.5 MiB free, download prebuilt `hm-bundle.tar.xz`, `hm-bundle.sha256`, `init.sh`, and `unxz` from Release `v0.3.2+` into `build/lx06/`, and run `./deploy/lx06/install-lx06.sh --standalone-asr --device-ip 192.168.1.10`.
       b) Verify ONLY `hm-core` (`HM_VOICE_EVENTS=0`) and `hm-gateway` (no `hm-kws`) run, `/tmp` stays < 45%, and `http://192.168.1.10:8930` returns HTTP 200.
3. Never commit real IPs, tokens, or credentials to Git. Ask before rebooting my NAS or modifying unrelated services.
```

### Prompt B — Known 128 MB `LX06` (Zero-Compile Release Install: Thin Gateway OR No-NAS Standalone Pure-ASR)
```text
My Xiaomi AI Speaker Pro (LX06) at 192.168.1.10 is the 128 MB RAM batch (MemTotal ~118 MB, /tmp ~59 MB). Download prebuilt Release `v0.3.2+` assets from `yes999zc/home-mate-gateway-linux` (no Rust toolchain needed) and set up whichever matches my environment (NEVER touch stock SquashFS `mtd4`/`mtd5`):

- Option 1 (I have a LAN NAS/server at 192.168.1.50 — Recommended):
  1. Deploy `yes999zc/home-mate` standard FULL Docker `hm-core` on 192.168.1.50 (`mkdir -p ./data && sudo chown -R 1000:1001 ./data && docker compose up -d`, NOT `--slim`, `HM_GATEWAY_ALLOW_LAN=1`, ports 8930/8932/8933-udp) and pair an admin token.
  2. Download `hm-lx06-thin.tar.xz`, `hm-lx06-thin.sha256`, `init.sh`, and `unxz` into `build/lx06/` and verify SHA-256.
  3. Run `./deploy/lx06/install-lx06.sh --thin --device-ip 192.168.1.10 --core-addr 192.168.1.50:8932 --device-id lx06-room1 --core-token "<TOKEN>"`.
  4. Verify `/tmp/hm-gateway.log` handshake succeeds and the speaker appears online at `http://192.168.1.50:8930`.

- Option 2 (I have NO NAS — 128 MB Standalone Pure-ASR trial):
  1. Confirm `/data` has >= 5.5 MiB free on 192.168.1.10.
  2. Download `hm-bundle.tar.xz`, `hm-bundle.sha256`, `init.sh`, and `unxz` into `build/lx06/` and verify SHA-256.
  3. Run `./deploy/lx06/install-lx06.sh --standalone-asr --device-ip 192.168.1.10 --device-id lx06-standalone`.
  4. Verify ONLY `hm-core` (`HM_VOICE_EVENTS=0`) and `hm-gateway` (no `hm-kws`) run, `http://192.168.1.10:8930` returns HTTP 200, and note the energy VAD + cloud ASR wake trade-offs.

- Optional DIY Customization (if I want to interrupt Home Mate playback by saying "小爱同学 / XiaoAi TongXue" in 128 MB non-KWS mode):
  Inspect `crates/gateway/src/firmware/lx06_vendor.rs` (`wants_pns` under `!local_kws_enabled` + `/tmp/mico_aivs_lab/instruction.log` native-wake detection to stop Home Mate playback), patch locally, and rebuild via `./tools/build_firmware_lx06.sh` (kept out of upstream defaults to preserve 256 MB dual-wake stability).
```

### Prompt C — Amazon Echo Dot 2 (`dot2`) End-to-End Build, Self-Sign & Provision
```text
Help me build and provision Home Mate onto my Amazon Echo Dot 2 (Target 1, `board-dot2`, `RS03QR` / `AEOBC`):

1. Prerequisites check:
   - Ensure Bootrom is unlocked via `https://github.com/yes999zc/firebreak` (`uvx firebreak@latest`) with stock `p10` backed up, and upstream `emOS` from `https://github.com/wilbowes/EchoMuse` (`emos/` directory) is flashed and connected to Wi-Fi via `em-wifi` (`cat /etc/os-release` shows `ID=emos`).
2. In `yes999zc/home-mate-gateway-linux`:
   - Do NOT run raw `cargo zigbuild` manually (Zig's musl SmpAllocator leaks RSS on-device). Always use `./tools/build_firmware.sh` (`rust-lld` + Rust musl `mallocng`, enforcing `tools/elf_assert.py` + 16 MiB `tools/size_gate.py`).
   - Run host checks first: `python3 tools/line_gate.py`, `cargo fmt --all -- --check`, 3-matrix `cargo clippy -- -D warnings`, and `cargo test --workspace --locked -- --test-threads=1`.
3. In sibling `yes999zc/home-mate`:
   - Generate my own Ed25519 signing key (`~/.home-mate/signing/release-signing-key.hex`), embed its pubkey into `deploy/release/release-pubkey.hex`, build `hm-release` (`./tools/build_release.sh`), full `hm-core` (`./tools/build_core.sh`), and `web/dist`, pack & sign `home-mate-release.tar`, build the seed with `python3 tools/build_bootstrap.py --allow-empty-wake-acks`, and run `./tools/hm-provision.sh --dry-run` before live activation.
   - Never copy acoustic calibration parameters from another Dot 2 unit.
```

---

## Local Build & Verification

> **Critical Build Rule**: Always build device release binaries using `tools/build_firmware*.sh` (`zig cc` for C deps + `rust-lld` with Rust's musl `mallocng` for final linking). **Never run raw `cargo zigbuild`** for production speaker binaries — Zig's bundled musl `SmpAllocator` leaks RSS monotonically during sustained audio playback and causes OOM on embedded speakers.

```bash
# 1. Host 3-Matrix Checks & Tests (Rust 1.100+)
python3 tools/line_gate.py
python3 tools/size_gate.py --self-test
sh -n deploy/lx06/init.sh && sh -n deploy/lx06/install-lx06.sh && bash -n tools/pack_lx06_bundle.sh
python3 tools/test_lx06_supervisor.py
bash tools/slot_decision_test.sh

cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --no-default-features --features board-lx06 --all-targets --locked -- -D warnings
cargo clippy --workspace --all-features --all-targets --locked -- -D warnings

cargo test --workspace --all-targets --locked -- --test-threads=1
cargo test --workspace --no-default-features --features board-lx06 --all-targets --locked -- --test-threads=1
cargo test --workspace --all-features --all-targets --locked -- --test-threads=1

# 2. Cross-Compile Device Firmware & Bundles
./tools/build_firmware.sh          # Target 1: Echo Dot 2 (armv7 + 16 MiB gate)
./tools/build_firmware_lx06.sh     # Target 2/3: LX06 gateway binary (aarch64)
./tools/pack_lx06_bundle.sh        # Target 2: LX06 256 MB full Scheme A bundle (<= 6.0 MiB)
./tools/pack_lx06_bundle.sh --thin           # Target 3A: LX06 128 MB thin gateway bundle (<= 1.5 MiB)
./tools/pack_lx06_bundle.sh --standalone-asr # Target 3B: LX06 128 MB standalone pure-ASR bundle (<= 6.0 MiB)
```

---

## Porting a New Linux Speaker

1. Add a `board-<name>` Cargo feature in `crates/gateway/Cargo.toml`.
2. Add a board module under `crates/gateway/src/firmware/` implementing the `Hardware` trait (ALSA capture/playback, LED ring, buttons, codec initialization).
3. Add a `DeviceProfile` preset in `crates/gateway/src/firmware/profile.rs` and wire dispatch in `FirmwareConfig::apply_profile` and `open_hardware`.
4. Add a `rust-lld` + Rust musl cross-compile script and verify all 3 feature matrices + size gate.

---

## License

Aligned with [`yes999zc/home-mate`](https://github.com/yes999zc/home-mate):
- **Open Source**: **GNU Affero General Public License v3.0 (`AGPL-3.0-only`)** ([`LICENSE`](LICENSE)).
- **Northbound v2 Protocol Exception**: **Apache License 2.0** ([`LICENSE-PROTOCOL-APACHE-2.0`](LICENSE-PROTOCOL-APACHE-2.0); see [`LICENSING.md`](LICENSING.md)).
- **Porting a New Board (e.g. Xiaomi `OH2P`)**: See [`docs/PORTING.md`](docs/PORTING.md).
- **Commercial / OEM Licensing**: Contact `zhangcong1985@gmail.com` / `yes999zc@163.com` ([https://harness.fan](https://harness.fan)).
- Third-party dependency notices: [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
