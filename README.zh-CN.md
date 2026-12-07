<div align="center">
  <h1>Home Mate Linux 统一硬件语音网关</h1>
  <p>
    <strong>自适应多板卡 Rust 嵌入式 Linux 硬件语音网关</strong>
  </p>
  <p>
    <em>正式合并原 Echo Dot 2（<code>board-dot2</code>）与小米小爱音箱 Pro LX06（<code>board-lx06</code>，自适应 256 MB 本体双唤醒 / 128 MB 瘦网关）两套硬件实现，通过 Northbound Protocol v2 对接 Home Mate Core。</em>
  </p>
  <p>
    <a href="README.md">English</a> ·
    <a href="README.zh-CN.md"><strong>简体中文</strong></a> ·
    <a href="https://harness.fan">官方网站 (harness.fan)</a>
  </p>
  <p>
    <img src="https://img.shields.io/badge/Gateway-Rust_(musl_static)-DEA584?style=flat-square&logo=rust&logoColor=white" alt="Rust Gateway" />
    <img src="https://img.shields.io/badge/Targets-Dot2_%7C_LX06--256M_%7C_LX06--128M-2563EB?style=flat-square" alt="Targets" />
    <img src="https://img.shields.io/badge/Protocol-Northbound_v0%2Fv2-16A34A?style=flat-square" alt="Northbound Protocol" />
    <img src="https://img.shields.io/badge/License-AGPL--3.0--only_%2B_Commercial-0F766E?style=flat-square" alt="License" />
  </p>
</div>

> [!NOTE]
> **统一公开仓声明**：本仓库正式合并并替代此前独立维护的 `home-mate-gateway-dot2` 与 `home-mate-gateway-lx06` 仓库。后续所有 Echo Dot 2 与小米 LX06（256 MB / 128 MB 自适应）固件构建、声学优化与 AI 部署脚本均在本仓统一发布。

---

## 生态定位与架构边界

<p align="center">
  <img src="docs/assets/architecture-v3-light.png" alt="Home Mate 统一四仓架构图" width="100%" />
</p>

本仓库是 **Home Mate** 统一四仓开源生态中的 **Linux 嵌入式多板卡硬件语音网关**：

| 仓库 | 最新版本 | 定位 | 关系 |
| :--- | :--- | :--- | :--- |
| **[`yes999zc/home-mate`](https://github.com/yes999zc/home-mate)** | [`v0.7.2`](https://github.com/yes999zc/home-mate/releases/tag/v0.7.2) | 核心边缘大脑（`hm-core` 全量版 / `--slim` 精简版 + Vue 3 控制台 + `DisplayImage` 投屏接口 + 家庭主脑委派 + Docker/NAS） | 监听 Northbound v2 TCP `:8932`（音箱本机回环或局域网 NAS Docker） |
| **`yes999zc/home-mate-gateway-linux`** *（本仓）* | [`v0.3.2`](https://github.com/yes999zc/home-mate-gateway-linux/releases/tag/v0.3.2) | Linux 统一多板卡硬件语音网关（Echo Dot 2 & 小米 LX06） | 独占/共享 ALSA、多麦 SpeexDSP AEC、双输出 STFT-ERB RES、离线 KWS 侧车（一语直达与本地退场）、灯环、实体按键与非侵入式守护进程 |
| **[`yes999zc/home-mate-gateway-esp32`](https://github.com/yes999zc/home-mate-gateway-esp32)** | [`v0.2.1`](https://github.com/yes999zc/home-mate-gateway-esp32/releases/tag/v0.2.1) | 全新 ESP-IDF 6.1 一仓三板 ESP32-S3 网关（CHD 3.5 寸纸墨屏全双工 S2S + `DisplayImage`、CubeBox 1.54 寸、无屏通用） | 通过 UDP `:8933` 自动发现并直连 Core TCP `:8932` |
| **[`yes999zc/home-mate-gateway-android`](https://github.com/yes999zc/home-mate-gateway-android)** | [`v2.6.4`](https://github.com/yes999zc/home-mate-gateway-android/releases/tag/v2.6.4) | Android 通用自适应 APK（含**小瑞像素桌宠**与**斐讯 R1 零编译一键安装包**） | 适配带屏音箱、4 寸 86 墙面屏、平板、主力机与斐讯 R1 |

**严格硬件与声学隔离原则**：
- 核心 `hm-core` 不包含任何硬件驱动分支；Linux 音箱全部通过本仓的 `Hardware` Trait + `DeviceProfile` + Cargo Feature 门控（`board-dot2` / `board-lx06`）适配，不同板卡编译期零冗余。
- **分硬件家族 KWS 隔离与 `config_apply_v2`**：**LX06**（`0.20 / 2.50`）与 **Android**（`0.22 / 3.00`）自带独立硬件家族默认灵敏度，**Dot2** 代码/侧车默认值为 `0.25 / 3.00`（实机标定生产基线 `0.32 / 2.50`），多房互不污染；运行期 KWS/EQ/LED/声学参数通过北向 **`config_apply_v2`** 协议下发，其中 KWS 采用延迟生效回执（`Persisted` -> 仅在 `hm-kws` 就绪回报后确认 `Active`，20 秒单调时钟超时保护）。单机音量上限、混音比例与 VAD 门限按单台实测保存，不跨机复制。
- **Sidecar VAD 块对齐与仅媒体闪避（`v0.3.0` · G2）**：`audio_chunk.vad_speech` 在每个 80 ms 音频块送入 `hm-kws` 前的固定点位单次锁存，并通过侧车代数标记将每次启停/重启隔离为单个 `None` 边界块（绝不跨重启拼接陈旧判定）。声学配置新增可选 `media_duck_db`（`0 > dB >= -60`）：当 TTS 语音流与媒体流重叠时，混音器仅对媒体通道衰减该分贝值——TTS 语音样本逐位不变，单独播歌时全音量播放。未配置（`None`，默认）时保持混音算术完全不变。
- **LX06 环形 360° 唤醒修复（`v0.3.0` · Issue #95）**：LX06 六麦阵列的高频（> 1.4 kHz）改为在 AEC 之后动态跟随能量最强的外围麦克风（+2.5 dB 迟滞、240 ms 驻留、10 ms 交叉淡入淡出），不再固定单麦，消除其后方的声学阴影；KWS 侧车新增软限幅 `--kws-gain`（LX06 为 `2.5`；Dot2 保持 `1.0` 逐样本直通，并与旧混音器逐位对比验证）。过期的 `hm-kws` 不再让唤醒侧车陷入重启循环：两个启动脚本都先询问 `hm-kws --version`，打包脚本拒绝与 `kws/driver.c` 不匹配的驱动，实际生效的增益通过 `kws_report.kws_gain` 上报北向（显示于 `devices[].kws.detail`）。
- **播歌唤醒与退场根因修复（`v0.2.1` · Issue #13 RC-1..RC-4）+ 全双工频域 STFT-ERB RES**：
  - **RC-1（`lx06.rs`）**：修正 LX06 采音参考通道增益/对齐问题，播放音乐期间完整保留近端人声高频辅音与齿音，避免线性 AEC 被参考过驱压垮。
  - **RC-2（`aec/res.rs`, `capture.rs`）**：单 FFT 双输出频域 **STFT-ERB 残余回声抑制器（RES）** 在**半双工播歌期间同步生效**（在线性 AEC 基础上额外提供约 `24 dB` 残余音乐/混响/谐波压制，同时保真送入 `hm-kws` 与 Silero VAD 的人声唤醒辅音），并在半双工切全双工时无损保留 OLA 尾帧。
  - **RC-3（`aec/mod.rs`, `capture.rs`）**：为 `direct_clean_ref` 板卡增加连续静默参考块看门狗，避免音乐短暂休止符误判 AEC 参考失效。
  - **RC-4（`kws.rs`, `role.rs`）**：纯音乐播放期间（`!voice && music`）允许本地退出词（`退下吧` / `停止播放`）即时打断停播；TTS 播报期保持峰值保持 `linear_post_db - ref_hold_db` 门限防自激。
  - **全双工 S2S（`capability = "full"`）**：在 **Echo Dot 2** 与 **小米 LX06 256 MB** 启用硬件参考 AEC 时支持按需全双工协商（总 ERLE 60–71 dB，残余回声 `-74 ~ -78.5 dBFS`，健康回放期连续直通 `echo_gated = false`，仅参考失锁时 fail-closed；开机默认仍为稳定半双工 `"half"`）。

---

## 三大设备目标与自适应部署模式

> **小米 LX06 部署前必查内存**：小米小爱音箱 Pro（`LX06`）存在 **256 MB 内存** 与 **128 MB 内存** 两种出厂批次！部署前请先 SSH 执行 `free -m` 或 `grep ^MemTotal /proc/meminfo`，`init.sh` 也会自动识别并分流：

| 目标形态 | 硬件型号与内存规格 | 目标架构与 Cargo Feature | 运行形态 | Core 位置与连接方式 |
| :--- | :--- | :--- | :--- | :--- |
| **目标 1：Amazon Echo Dot 2 (`dot2`)** | Echo Dot 2 (`AEOBC` / `RS03QR`), 512 MB RAM | `armv7-unknown-linux-musleabihf`<br/>`board-dot2`（默认）+ `clock32` | 本机独立运行：全量 `hm-core` + `hm-gateway` + 本地 `hm-kws`（代码默认 `0.25/3.00`；实机标定基线 `0.32/2.50`），7 麦 + ch8 回环 AEC、12 颗灯环、A/B 槽 OTA | **音箱本机** 全量 `hm-core`，回环 `127.0.0.1:8932` |
| **目标 2：小米小爱 Pro `LX06` 256 MB (`lx06-256m`，已实机验收)** | `LX06` 256 MB 批次（`MemTotal >= 180,000 kB`，`/tmp` 约 120 MiB） | `aarch64-unknown-linux-musl`<br/>`--no-default-features --features board-lx06` | 本机独立双唤醒：`hm-core --slim` + `hm-gateway` + 本地 `hm-kws`（`0.20/2.50`，`gateway_vad`，KWS 输入增益 `2.5`——环形 360° 高频融合，Issue #95），方案 A（零改动 SquashFS），与原厂小爱共存 | **音箱本机** `hm-core --slim`，回环 `127.0.0.1:8932` |
| **目标 3A：小米小爱 Pro `LX06` 128 MB 瘦网关（实验性 · 需 NAS）** | `LX06` 128 MB 批次（`MemTotal < 180,000 kB`，约 118 MB RAM、`/tmp` 约 59 MiB） | `aarch64-unknown-linux-musl`<br/>`--no-default-features --features board-lx06` | 实验性仅网关瘦客户端：`hm-lx06-thin.tar.xz`（压缩 ~607 KB），不跑本机 `hm-core` 与 `hm-kws`，零改动 SquashFS *（尚未经 128 MB 真机验收）* | **局域网 NAS / 服务器上的全量 Docker `hm-core`**（带 Silero VAD，直连局域网 `:8932` 或 SSH 反向隧道） |
| **目标 3B：小米小爱 Pro `LX06` 128 MB 无 NAS 单机纯 ASR（实验性 · 不推荐）** | `LX06` 128 MB 批次（`MemTotal < 180,000 kB`，无 NAS/服务器） | `aarch64-unknown-linux-musl`<br/>`--no-default-features --features board-lx06` | 实验性本机纯 ASR：`hm-core --slim`（`HM_VOICE_EVENTS=0`）+ `hm-gateway`，**跳过 `hm-kws`**；原厂小爱后仅剩 ~51 MiB 内存，极易高负载卡顿与唤醒困难 | **音箱本机** `hm-core --slim`，回环 `127.0.0.1:8932` *（不建议日常使用）* |

> **关于非 Pro 版小爱音箱**：目前仅内置验证 **LX06（小米小爱音箱 Pro）**；非 Pro 型号可参考文末 [移植新 Linux 音箱指南](#移植新-linux-音箱指南)。

---

## 分目标部署说明

### 目标 1：Amazon Echo Dot 2 (`dot2` · 高阶极客向)
- **前提条件（从原厂到 `emOS`）**：
  1. 在 macOS / Linux 上安装 `uv`（`curl -LsSf https://astral.sh/uv/install.sh | sh`），再用 **[`yes999zc/firebreak`](https://github.com/yes999zc/firebreak)**（`uvx firebreak@latest`，基于 `amonet`）通过 Micro-USB 数据线解锁 Bootrom 并备份原厂 `p10`（解锁前切勿在 Alexa App 里联网升级）。
  2. 克隆上游 **[`wilbowes/EchoMuse`](https://github.com/wilbowes/EchoMuse)**，按其 **[`emos/`](https://github.com/wilbowes/EchoMuse/tree/main/emos)** 目录向导（`emos-v0.10+`）用本机内核/DTB 刷入 **`emOS`** 轻量 Linux 音频底座（后续如需返回 TWRP，执行 `/init recovery` 即可），并在 USB 串口执行 `em-wifi` 连上家庭 Wi-Fi（确认返回 `ID=emos`）。
- **构建与部署**：`./tools/build_firmware.sh`（使用 `rust-lld` + Rust musl `mallocng` 链接，并强制过 `elf_assert.py` 与 16 MiB 体积门禁），随后按 **[`yes999zc/home-mate` Echo Dot 2 安装章节](https://github.com/yes999zc/home-mate/blob/main/README.zh-CN.md#36-amazon-echo-dot-2第二代--高阶向)** 完成自签名打包、`build_bootstrap.py` 制种与 `./tools/hm-provision.sh` 一键串口刷入。

### 目标 2：小米小爱音箱 Pro `LX06` 256 MB (`lx06-256m`)
- **前提条件**：
  - 仅限**黑色圆柱款 LX06**（底部标签型号 `LX06`，非白色 L05C/L09A），且已按 [idootop/open-xiaoai](https://github.com/idootop/open-xiaoai) 开启 22 端口 Root SSH（**提醒**：LX06 解锁 Root SSH 通常需要**拆机并接 USB-TTL 串口线**，选购前请先了解）。
  - SSH 确认 `MemTotal >= 180,000 kB` 且 `/data` 剩余空间 `>= 6.0 MiB`（`df -h /data`）。
  - **电脑系统**：下方脚本为 POSIX Shell，macOS / Linux 直接执行；**Windows 用户请在 WSL 或 Git Bash 中执行**。
- **零变砖方案 A**：原厂 `mtd4 / mtd5` SquashFS **0 字节改动**；随时执行 `ssh root@192.168.1.10 'rm -rf /data/hm /data/init.sh && reboot'` 恢复纯原厂小爱。
- **零编译一条命令直装（推荐：自动解析最新 Release 并校验下载主包与 KWS 包）**：
  ```bash
  # 自动从最新 GitHub Release 下载并校验 hm-bundle.tar.xz、hm-kws-lx06.tar.xz、init.sh、unxz 与 SHA256SUMS.txt
  # 无需本地编译 Rust，也无需手动起局域网 HTTP 服务器：
  ./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10

  # 国内网络可选附加加速前缀：
  ./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10 --mirror-prefix https://ghfast.top/

  # 如需离线 / 局域网自托管（或本地 `./tools/pack_lx06_bundle.sh` 自建后安装）：
  # python3 -m http.server 18089 --directory build/lx06
  # ./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10 --no-download --kws-url http://192.168.1.50:18089/hm-kws-lx06.tar.xz
  ```
- **装完后验收与切换**：浏览器打开 `http://192.168.1.10:8930` 按 [主仓 3.9 节速查表](https://github.com/yes999zc/home-mate/blob/main/README.zh-CN.md#39-首次控制台配置llm--asr--tts--s2s-全双工与唤醒词速查) 配通 LLM / ASR / TTS，喊默认唤醒词 `你好小瑞` 即可对话；长按音箱顶部「播放/暂停」键 1.5 秒（`lx06-switch-watch`）即可在双唤醒（`homemate`）与原厂小爱独占模式（`xiaoai-pinned`）间自由切换。

### 目标 3：小米小爱音箱 Pro `LX06` 128 MB 批次（实验性支持：有 NAS 瘦网关 / 无 NAS 单机纯 ASR）

> [!WARNING]
> **实验性 / 尚未经 128 MB 真机验收 — 请务必降低预期**：
> 维护者目前仅持有并长期验收了 **256 MB 批次 LX06**，**以下 128 MB 模式均属实验性支持，尚未在 128 MB 真机上做过长期压测与调优**。128 MB 批次跑完原厂小爱后可用内存仅剩约 **51 MiB**，已有社区 128 MB 真机用户反馈，在保留原厂小爱共存的情况下容易出现 **严重卡顿、CPU load 过载、内存吃紧，甚至连原厂“小爱同学”都唤醒困难**：
> - **方案 3B（无 NAS 单机 `--standalone-asr`）不推荐日常使用**：`/tmp` 是内存盘，解包 `hm-core`（~13.6 MiB）+ 运行态会把剩余内存压到极限，极易触发闪存反复换页和卡顿。
> - **方案 3A（有 NAS 瘦网关 `--thin`）**虽大幅降低了内存占用，但当前网关待机期仍与原厂小爱共用麦克风运行实时采音/AEC 且无本机 KWS，在 128 MB 上仍可能出现 CPU 争抢与唤醒变慢，体验明显不如 256 MB。
> - **务实建议**：想稳定体验 LX06 双唤醒请优先使用 **256 MB 批次**；手头是 128 MB 批次且不想折腾调优的话，更推荐用闲置安卓手机/平板/86 屏搭配 **Android APK + NAS Docker Core**（随时可通过 `rm -rf /data/hm /data/init.sh && reboot` 一键恢复纯原厂小爱）。

> **社区致谢**：特别感谢 **[@jiantongzh](https://github.com/jiantongzh)** 实机验证 128 MB 批次 LX06 规格并贡献最初的 Thin Mode 瘦网关设计！
> **免编译直装**：`v0.0.54` 起 GitHub Releases 已同时挂载预编译成品包（`hm-lx06-thin.tar.xz` 约 `607 KB`、`hm-bundle.tar.xz` 约 `5.0 MiB`、`init.sh`、`unxz` 与 `SHA256SUMS.txt`），**无需安装 Rust 交叉编译工具链即可直接下载安装**。

#### 方案 3A（实验性 · 需家里有 NAS / 电脑 / 软路由）：128 MB 瘦网关 (`--thin`) + NAS 全量 Docker `hm-core`
音箱端只跑 `hm-gateway`（不跑本机 `hm-core` 和 `hm-kws`），由局域网 NAS/服务器上的**标准全量版 Docker `hm-core`**（内置 Silero 神经网络 VAD，切勿使用 `--slim`）处理对话与语音：

```bash
# 1. 在 NAS / 服务器部署标准全量版 Docker hm-core（开启 HM_GATEWAY_ALLOW_LAN=1，并在 :8930 配对令牌）
git clone https://github.com/yes999zc/home-mate.git && cd home-mate && mkdir -p ./data && sudo chown -R 1000:1001 ./data && docker compose up -d

# 2. 免编译下载 v0.3.2 瘦网关成品包并安装到 128 MB LX06（macOS/Linux；Windows 请在 WSL/Git Bash 中执行）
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
  --core-token "<NAS控制台配对令牌>"
```
*（`--allow-lan-core` 仍严格仅放行回环 + RFC 1918 私网 + Tailscale `100.64/10` + IPv6 ULA `fc00::/7`，**永远拒绝公网 IP**；`--core-token` 以 `chmod 600` 存入 `/data/hm/core.token` 并通过环境变量注入。省略 `--core-addr` 则走 SSH 反向隧道 `127.0.0.1:8932`。提醒：128 MB 模式不跑本地 KWS，装完必先在 `:8930` 配通 ASR 才能唤醒。）*

#### 方案 3B（实验性 · 不推荐日常使用）：128 MB 本机纯 ASR 模式 (`--standalone-asr`)
仅作无 NAS 场景的实验参考：跳过本地 `hm-kws`，在本机运行 **`hm-core --slim`（`HM_VOICE_EVENTS=0`）+ `hm-gateway` + `:8930` 控制台**（`/data` 需 ≥ `5.5 MiB` 空闲）。由于 `/tmp` 是内存盘且原厂小爱后仅剩 ~51 MiB 可用，128 MB 真机极易出现内存吃紧、load 过高和唤醒困难，**不建议当作日常主力方案**：

```bash
# 1. 免编译下载 v0.3.2 主包（也可运行 ./tools/pack_lx06_bundle.sh --standalone-asr 自行编译）
git clone https://github.com/yes999zc/home-mate-gateway-linux.git && cd home-mate-gateway-linux
mkdir -p build/lx06
for f in hm-bundle.tar.xz hm-bundle.sha256 init.sh unxz SHA256SUMS.txt; do
  curl -fL "https://github.com/yes999zc/home-mate-gateway-linux/releases/download/v0.3.2/$f" -o "build/lx06/$f"
done
(cd build/lx06 && grep -E 'hm-bundle|init\.sh|unxz' SHA256SUMS.txt | shasum -a 256 -c -)
chmod +x build/lx06/init.sh build/lx06/unxz

# 2. 一键安装到 128 MB LX06（零 NAS 依赖，安装完直接访问 http://192.168.1.10:8930）
./deploy/lx06/install-lx06.sh \
  --standalone-asr \
  --device-ip 192.168.1.10 \
  --device-id lx06-standalone
```

#### 128 MB 两种模式的架构取舍（如实告知）
1. **方案 3A（瘦网关 + NAS）**：依赖局域网 NAS 与 Wi-Fi，无音箱端本地 KWS，但 NAS 侧拥有完整 **Silero 神经网络 VAD**（抗环境噪音准、不乱费 ASR 额度），且音箱内存最宽裕（剩 ~50 MiB）。
2. **方案 3B（无 NAS 单机纯 ASR）**：完全不依赖 NAS、开箱即用 `:8930` 控制台；但因关闭了 `hm-kws` 且 `--slim` 自动回退到**能量 VAD + 云端 ASR 唤醒**，存在以下取舍：① 电视/环境较吵时能量 VAD 容易误送背景音去云端 ASR；② 唤醒比本地 KWS 慢约 `0.5~1.5 秒`；③ 无本地热词打断/本地退出词，放歌期间语音打断较弱（可通过物理按键、控制台或手机 App 控播；进阶玩法亦可让 AI 助手按下方提示词修改 `lx06_vendor.rs` 实现“放歌时喊小爱同学直接打断”）。
3. **默认自动分流**：`deploy/lx06/init.sh` 在 `MemTotal < 180000` kB 时默认自动进入安全的瘦模式（3A）；仅当显式写入 `/data/hm/standalone-asr`（由 `--standalone-asr` 安装）或 `HM_STANDALONE_ASR=1` 时启用单机纯 ASR 模式（3B）。

---

## AI 编程助手一键部署提示词

### 提示词 A：小米小爱音箱 Pro (`LX06`) 智能自适应部署（256 MB / 128 MB 三模式自动分流）
```text
请帮我把 Home Mate 部署到我的小米小爱音箱 Pro（LX06），音箱局域网 IP 是 192.168.1.10（已通过 open-xiaoai 开启 root SSH）；如果我有局域网 NAS/服务器，IP 是 192.168.1.50（若没有 NAS，请告知我改走 128 MB 无 NAS 单机纯 ASR 模式）。

请严格遵守以下安全与架构规则：
1. 严禁修改原厂 SquashFS 分区（mtd4 / mtd5），仅允许使用零变砖的方案 A（只写 /data/hm 与 /data/init.sh）。
2. 第一步必须先 SSH 登录 root@192.168.1.10，执行 `free -m`、`grep ^MemTotal /proc/meminfo` 和 `df -h /data /tmp`，根据实测内存自动分流：
   - 若 MemTotal >= 180000 kB（256 MB 批次 -> 目标 2 本机独立双唤醒）：
     a) 确认 /data 剩余 >= 6 MiB，直接执行 `./deploy/lx06/install-lx06.sh --device-ip 192.168.1.10`（自动解析最新 Release 并校验下载 `hm-bundle.tar.xz`、`hm-kws-lx06.tar.xz` 与 `SHA256SUMS.txt`；国内可加 `--mirror-prefix <镜像前缀>`，离线或局域网托管可传 `--kws-url http://192.168.1.50:18089/hm-kws-lx06.tar.xz`）。
     b) 验证音箱上 `hm-core`、`hm-gateway`、`hm-kws` 均在线，`http://192.168.1.10:8930` 返回 200，且 `/api/v0/mode` 显示 LX06 灵敏度 `0.20 / 2.50`。
   - 若 MemTotal < 180000 kB（128 MB 批次）：
     * 【优先·有 NAS -> 方案 3A 瘦网关模式】：
       a) 先在 NAS/服务器（192.168.1.50）部署 `yes999zc/home-mate` 标准全量版（FULL）Docker `hm-core`（`mkdir -p ./data && sudo chown -R 1000:1001 ./data && docker compose up -d`，切勿用 `--slim`，开启 `HM_GATEWAY_ALLOW_LAN=1` 并配对管理员令牌）。
       b) 从 `yes999zc/home-mate-gateway-linux` 最新 Release（v0.3.2+）直接下载 `hm-lx06-thin.tar.xz`、`hm-lx06-thin.sha256`、`init.sh`、`unxz` 到 `build/lx06/`（无需 Rust 编译），执行 `./deploy/lx06/install-lx06.sh --thin --device-ip 192.168.1.10 --core-addr 192.168.1.50:8932 --core-token "<令牌>"`。
       c) 验证音箱只运行 `hm-gateway` 且在 `http://192.168.1.50:8930` 显示在线。
     * 【无 NAS 尝鲜 -> 方案 3B 本机纯 ASR 模式】：
       a) 确认 `/data` 剩余 >= 5.5 MiB，从最新 Release（v0.3.2+）下载 `hm-bundle.tar.xz`、`hm-bundle.sha256`、`init.sh`、`unxz` 到 `build/lx06/`（免编译），执行 `./deploy/lx06/install-lx06.sh --standalone-asr --device-ip 192.168.1.10`。
       b) 验证音箱只运行 `hm-core`（含 `HM_VOICE_EVENTS=0`）与 `hm-gateway`（无 `hm-kws`）、`/tmp` 占用 < 45%、且 `http://192.168.1.10:8930` 返回 200。
3. 严禁把任何真实 IP、Token 或密钥写入 Git；操作 NAS 重启或已有服务前请先征求我的确认。
```

### 提示词 B：已知 128 MB 批次 `LX06`（免编译直装：有 NAS 瘦网关 / 无 NAS 单机纯 ASR）
```text
我确认我的小米小爱音箱 Pro（LX06，IP 192.168.1.10）是 128 MB 内存批次（MemTotal 约 118 MB，/tmp 约 59 MB）。请直接下载 `yes999zc/home-mate-gateway-linux` 最新 Release（v0.3.2+）预编译包（无需本地编译 Rust），按我手头环境二选一完成部署（绝不触碰原厂 SquashFS `mtd4`/`mtd5`）：

- 选项 1（我有 NAS/电脑，IP 192.168.1.50，推荐）：
  1. 在 NAS 部署 `yes999zc/home-mate` 标准全量版 Docker `hm-core`（`mkdir -p ./data && sudo chown -R 1000:1001 ./data && docker compose up -d`，不要用 `--slim`，开启 `HM_GATEWAY_ALLOW_LAN=1`，开放 8930/8932/8933-udp）并立即配对管理员令牌。
  2. 下载 `hm-lx06-thin.tar.xz`、`hm-lx06-thin.sha256`、`init.sh`、`unxz` 到 `build/lx06/` 并校验 SHA-256。
  3. 执行 `./deploy/lx06/install-lx06.sh --thin --device-ip 192.168.1.10 --core-addr 192.168.1.50:8932 --device-id lx06-room1 --core-token "<令牌>"`。
  4. 验证 `/tmp/hm-gateway.log` 握手成功且音箱出现在 `http://192.168.1.50:8930`。

- 选项 2（我没有 NAS，想先在 128 MB 音箱上单机纯 ASR 尝鲜）：
  1. 确认音箱 `/data` 剩余空间 >= 5.5 MiB。
  2. 下载 `hm-bundle.tar.xz`、`hm-bundle.sha256`、`init.sh`、`unxz` 到 `build/lx06/` 并校验 SHA-256。
  3. 执行 `./deploy/lx06/install-lx06.sh --standalone-asr --device-ip 192.168.1.10 --device-id lx06-standalone`。
  4. 验证音箱仅运行 `hm-core`（`HM_VOICE_EVENTS=0`）和 `hm-gateway`（不运行 `hm-kws`），`http://192.168.1.10:8930` 返回 200，并提醒我该模式使用能量 VAD + 云端 ASR 唤醒。

- 可选进阶改造（如我希望 128 MB 无 KWS 模式下“放歌时喊一声‘小爱同学’就能把小瑞打断停播”）：
  请参考 `crates/gateway/src/firmware/lx06_vendor.rs`（`wants_pns` 与 `!local_kws_enabled` 分支，以及监听 `/tmp/mico_aivs_lab/instruction.log` 原厂唤醒事件触发停播），在本地为我做一版针对 `!local_kws_enabled` 模式的定制改动，再用 `./tools/build_firmware_lx06.sh` 重编打包部署（默认发布版为保障 256 MB 双唤醒稳定性不包含此项改动）。
```

### 提示词 C：Amazon Echo Dot 2 (`dot2`) 端到端编译、自签名与串口部署
```text
请帮我编译并部署 Amazon Echo Dot 2（目标 1，`board-dot2`，型号 `RS03QR` / `AEOBC`）版本的 Home Mate：

1. 前置检查：
   - 确认已用 `https://github.com/yes999zc/firebreak`（`uvx firebreak@latest`）解锁并备份原厂 `p10`，且已从上游 `https://github.com/wilbowes/EchoMuse`（`emos/` 目录）刷入 `emOS` 底座并通过串口 `em-wifi` 联网（`cat /etc/os-release` 返回 `ID=emos`）。
2. 在 `yes999zc/home-mate-gateway-linux` 下：
   - 切勿直接手打裸 `cargo zigbuild`（Zig 自带 musl 的 SmpAllocator 会导致设备端 RSS 持续上涨触发 OOM），请务必使用 `./tools/build_firmware.sh`（`rust-lld` + Rust musl `mallocng`，自动执行 `elf_assert.py` 与 16 MiB `size_gate.py`）。
   - 编译前先执行本地校验：`python3 tools/line_gate.py`、`cargo fmt --all -- --check`、三矩阵 `cargo clippy -- -D warnings` 与 `cargo test --workspace --locked -- --test-threads=1`。
3. 在平级目录 `yes999zc/home-mate` 下：
   - 生成我自己的 Ed25519 密钥（`~/.home-mate/signing/release-signing-key.hex`），把公钥写入 `deploy/release/release-pubkey.hex` 后编 `hm-release`（`./tools/build_release.sh`）、全量 `hm-core`（`./tools/build_core.sh`）与 `web/dist`，用 `hm-release pack` 签名打包，运行 `python3 tools/build_bootstrap.py --allow-empty-wake-acks` 生成种子包，先跑 `./tools/hm-provision.sh --dry-run` 预检再正式激活；声学参数按单台实测，切勿跨机复制。
```

---

## 本地构建与测试

> **关键构建规则**：所有发布二进制必须通过 `tools/build_firmware*.sh` 构建（`zig cc` 编译 C 依赖 + `rust-lld` 最终链接 Rust musl `mallocng`），**切勿直接手打 `cargo zigbuild`**。

```bash
# 1. 主机三矩阵校验与测试（Rust 1.100+）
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

# 2. 交叉编译设备固件与打包
./tools/build_firmware.sh          # 目标 1：Echo Dot 2 (armv7 + 16 MiB 门禁)
./tools/build_firmware_lx06.sh     # 目标 2/3：LX06 网关二进制 (aarch64)
./tools/pack_lx06_bundle.sh        # 目标 2：LX06 256 MB 方案 A 完整包 (<= 6.0 MiB)
./tools/pack_lx06_bundle.sh --thin           # 目标 3A：LX06 128 MB 瘦网关包 (<= 1.5 MiB)
./tools/pack_lx06_bundle.sh --standalone-asr # 目标 3B：LX06 128 MB 无 NAS 单机纯 ASR 包 (<= 6.0 MiB)
```

---

## 移植新 Linux 音箱指南

1. 在 `crates/gateway/Cargo.toml` 中新增 `board-<name>` Feature。
2. 在 `crates/gateway/src/firmware/` 下实现 `Hardware` Trait（ALSA 采集/播放、灯环、按键、Codec 初始化）。
3. 在 `crates/gateway/src/firmware/profile.rs` 中补充对应的 `DeviceProfile` 预设，并接入 `FirmwareConfig::apply_profile` 与 `open_hardware`。
4. 添加 `rust-lld` + Rust musl 交叉编译脚本并通过三矩阵 `clippy` / `test` 与体积门禁。

---

## 许可协议

与 [`yes999zc/home-mate`](https://github.com/yes999zc/home-mate) 保持统一双许可模型：
- **开源使用**：**GNU Affero General Public License v3.0 (`AGPL-3.0-only`)**（[`LICENSE`](LICENSE)）。
- **北向 v2 协议例外**：**Apache License 2.0**（[`LICENSE-PROTOCOL-APACHE-2.0`](LICENSE-PROTOCOL-APACHE-2.0)，详见 [`LICENSING.md`](LICENSING.md)）。
- **移植新主板（如小米 `OH2P`）**：参考 [`docs/PORTING.md`](docs/PORTING.md)。
- **商业授权 / OEM 预装**：请联系 `zhangcong1985@gmail.com` / `yes999zc@163.com`（官网：[https://harness.fan](https://harness.fan)）。
- 第三方依赖许可致谢见 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。
