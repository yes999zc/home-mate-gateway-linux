# Third-Party Licenses & Notices

Home Mate Linux Device Gateway (`home-mate-gateway-linux`) incorporates or interoperates with the following open-source software components, DSP libraries, and bundled release utilities. We gratefully acknowledge their authors and maintainers.

## 1. Rust Crates (`hm-gateway` `0.3.1`)

All 46 external registry packages in `Cargo.lock` (9 direct dependencies + 37 transitive dependencies, verified against `cargo metadata --format-version 1 --locked`):

### Direct Dependencies (9 crates)

| Crate | Version | License | Repository | Usage & Notes |
| :--- | :--- | :--- | :--- | :--- |
| `base64` | `0.22.1` | `MIT OR Apache-2.0` | https://github.com/marshallpierce/rust-base64 | Inline WAV/PCM payload framing |
| `cc` | `1.11.1` | `MIT OR Apache-2.0` | https://github.com/rust-lang/cc-rs | Build-only: compiling embedded SpeexDSP C sources |
| `libc` | `0.2.191` | `MIT OR Apache-2.0` | https://github.com/rust-lang/libc | Linux ALSA ioctl, evdev input, wake_lock, and armv7 `clock32` bindings |
| `serde` | `1.0.229` | `MIT OR Apache-2.0` | https://github.com/serde-rs/serde | Northbound v0/v2 LDJSON frame serialization (`derive`) |
| `serde_json` | `1.0.154` | `MIT OR Apache-2.0` | https://github.com/serde-rs/json | Northbound v0/v2 LDJSON frame encoding and decoding |
| `thiserror` | `2.0.21` | `MIT OR Apache-2.0` | https://github.com/dtolnay/thiserror | Structured error types |
| `tokio` | `1.54.1` | `MIT` | https://github.com/tokio-rs/tokio | Async runtime for Northbound TCP LDJSON transport and supervision |
| `tracing` | `0.1.44` | `MIT` | https://github.com/tokio-rs/tracing | Diagnostics & structured logging |
| `tracing-subscriber` | `0.3.23` | `MIT` | https://github.com/tokio-rs/tracing | Structured log subscriber (`env-filter`, optional under `board-dot2`) |

### Transitive Dependencies (37 crates)

| Crate | Version | License | Repository |
| :--- | :--- | :--- | :--- |
| `aho-corasick` | `1.1.5` | `Unlicense OR MIT` | https://github.com/BurntSushi/aho-corasick |
| `bytes` | `1.12.1` | `MIT` | https://github.com/tokio-rs/bytes |
| `cfg-if` | `1.0.5` | `MIT OR Apache-2.0` | https://github.com/rust-lang/cfg-if |
| `find-msvc-tools` | `0.1.15` | `MIT OR Apache-2.0` | https://github.com/rust-lang/cc-rs |
| `itoa` | `1.0.18` | `MIT OR Apache-2.0` | https://github.com/dtolnay/itoa |
| `lazy_static` | `1.5.1` | `MIT OR Apache-2.0` | https://github.com/rust-lang-nursery/lazy-static.rs |
| `log` | `0.4.35` | `MIT OR Apache-2.0` | https://github.com/rust-lang/log |
| `matchers` | `0.2.0` | `MIT` | https://github.com/hawkw/matchers |
| `memchr` | `2.8.3` | `Unlicense OR MIT` | https://github.com/BurntSushi/memchr |
| `mio` | `1.2.4` | `MIT` | https://github.com/tokio-rs/mio |
| `nu-ansi-term` | `0.50.3` | `MIT` | https://github.com/nushell/nu-ansi-term |
| `once_cell` | `1.21.4` | `MIT OR Apache-2.0` | https://github.com/matklad/once_cell |
| `pin-project-lite` | `0.2.17` | `Apache-2.0 OR MIT` | https://github.com/taiki-e/pin-project-lite |
| `proc-macro2` | `1.0.107` | `MIT OR Apache-2.0` | https://github.com/dtolnay/proc-macro2 |
| `quote` | `1.0.47` | `MIT OR Apache-2.0` | https://github.com/dtolnay/quote |
| `regex-automata` | `0.4.18` | `MIT OR Apache-2.0` | https://github.com/rust-lang/regex |
| `regex-syntax` | `0.8.11` | `MIT OR Apache-2.0` | https://github.com/rust-lang/regex |
| `serde_core` | `1.0.229` | `MIT OR Apache-2.0` | https://github.com/serde-rs/serde |
| `serde_derive` | `1.0.229` | `MIT OR Apache-2.0` | https://github.com/serde-rs/serde |
| `sharded-slab` | `0.1.7` | `MIT` | https://github.com/hawkw/sharded-slab |
| `shlex` | `2.0.1` | `MIT OR Apache-2.0` | https://github.com/comex/rust-shlex |
| `smallvec` | `1.16.5` | `MIT OR Apache-2.0` | https://github.com/servo/rust-smallvec |
| `socket2` | `0.6.5` | `MIT OR Apache-2.0` | https://github.com/rust-lang/socket2 |
| `syn` | `2.0.119` | `MIT OR Apache-2.0` | https://github.com/dtolnay/syn |
| `syn` | `3.0.9` | `MIT OR Apache-2.0` | https://github.com/dtolnay/syn |
| `thiserror-impl` | `2.0.21` | `MIT OR Apache-2.0` | https://github.com/dtolnay/thiserror |
| `thread_local` | `1.1.10` | `MIT OR Apache-2.0` | https://github.com/Amanieu/thread_local-rs |
| `tokio-macros` | `2.7.2` | `MIT` | https://github.com/tokio-rs/tokio |
| `tracing-attributes` | `0.1.31` | `MIT` | https://github.com/tokio-rs/tracing |
| `tracing-core` | `0.1.36` | `MIT` | https://github.com/tokio-rs/tracing |
| `tracing-log` | `0.2.0` | `MIT` | https://github.com/tokio-rs/tracing |
| `unicode-ident` | `1.0.27` | `(MIT OR Apache-2.0) AND Unicode-3.0` | https://github.com/dtolnay/unicode-ident |
| `valuable` | `0.1.1` | `MIT` | https://github.com/tokio-rs/valuable |
| `wasi` | `0.11.1+wasi-snapshot-preview1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | https://github.com/bytecodealliance/wasi |
| `windows-link` | `0.2.1` | `MIT OR Apache-2.0` | https://github.com/microsoft/windows-rs |
| `windows-sys` | `0.61.2` | `MIT OR Apache-2.0` | https://github.com/microsoft/windows-rs |
| `zmij` | `1.0.23` | `MIT` | https://github.com/dtolnay/zmij |

## 2. DSP, Keyword Spotting, Bundled Release Assets & Hardware Unlock Prerequisites

| Component | License | Source & Attribution |
| :--- | :--- | :--- |
| `speexdsp` | `BSD-3-Clause` | Multi-channel Acoustic Echo Cancellation (AEC) MDF & preprocessing DSP primitives (https://github.com/xiph/speexdsp) — full copyright & disclaimer below |
| `unxz` (`xzminidec` from XZ Embedded + `musl`) | `0BSD / Public Domain` + `MIT` | Standalone static aarch64 `.xz` decompressor shipped in LX06 Releases (https://tukaani.org/xz/embedded.html, https://musl.libc.org/) |
| `silero_vad.onnx` (Silero VAD v4, in `hm-bundle.tar.xz`) | `MIT` | Copyright (c) Silero Team (https://github.com/snakers4/silero-vad) |
| `hm-core` + `web/` (bundled in `hm-bundle.tar.xz`) | `AGPL-3.0-only` (+ third-party crates) | Incorporates `symphonia` (`MPL-2.0`, unmodified upstream source at https://github.com/pdeljanov/Symphonia), `ring` (`Apache-2.0 AND ISC`), `webpki-roots` (`CDLA-Permissive-2.0`), `icu_*`/`unicode-*` (`Unicode-3.0`), `rusqlite`/SQLite (`MIT`/`Public Domain`), and `vue` / `vue-router` (`MIT`) / `lucide-vue-next` (`ISC`). See `yes999zc/home-mate/THIRD_PARTY_NOTICES.md`. |
| `sherpa-onnx` (`libsherpa-onnx-c-api.so`, in `hm-kws-lx06.tar.xz`) | `Apache-2.0` | Local offline Zipformer KWS sidecar runtime — https://github.com/k2-fsa/sherpa-onnx |
| `sherpa-onnx-kws-zipformer-wenetspeech-3.3M` (`model/*.onnx`, `tokens.txt`, in `hm-kws-lx06.tar.xz`) | `Apache-2.0` | Chinese Zipformer streaming KWS model weights (k2-fsa) — https://github.com/k2-fsa/sherpa-onnx/releases/tag/kws-models |
| `onnxruntime` (`libonnxruntime.so`, in `hm-kws-lx06.tar.xz`) | `MIT` | ONNX Runtime shared library used by `hm-kws` — https://onnxruntime.ai/ |
| Debian arm64 `glibc` runtime (`ld-linux-aarch64.so.1`, `libc.so.6`, `libm.so.6`, `libdl.so.2`, `libpthread.so.0`, `librt.so.1`, in `hm-kws-lx06.tar.xz`) | `LGPL-2.1-or-later` | Unmodified upstream Debian arm64 `libc6` shared libraries, dynamically linked by `hm-kws` (users may relink/replace these `.so` files in `/tmp/hm-kws`; corresponding upstream source packages are published by Debian at https://packages.debian.org/source/bookworm/glibc and https://snapshot.debian.org/package/glibc/) |
| Debian arm64 GCC runtime (`libstdc++.so.6`, `libgcc_s.so.1`, in `hm-kws-lx06.tar.xz`) | `GPL-3.0-or-later WITH GCC-exception-3.1` | Unmodified upstream Debian arm64 `libstdc++6` and `libgcc-s1` shared libraries (corresponding upstream source packages at https://packages.debian.org/source/bookworm/gcc-12 and https://snapshot.debian.org/package/gcc-12/) |
| `open-xiaoai` (External prerequisite on LX06) | `MIT` | Independently used by end users to obtain root SSH on Xiaomi LX06 speakers — https://github.com/idootop/open-xiaoai |
| `firebreak` / `amonet` (External prerequisite on Echo Dot 2) | `MIT` / `GPL` | Independently used by end users to unlock Echo Dot 2 Bootrom over USB — https://github.com/yes999zc/firebreak |

## 3. Verbatim BSD-3-Clause Notice (`speexdsp`)

```text
Copyright 2002-2008 	Xiph.org Foundation
Copyright 2002-2008 	Jean-Marc Valin
Copyright 2005-2007	Analog Devices Inc.
Copyright 2005-2008	Commonwealth Scientific and Industrial Research
                        Organisation (CSIRO)
Copyright 1993, 2002, 2006 David Rowe
Copyright 2003 		EpicGames
Copyright 1992-1994	Jutta Degener, Carsten Bormann

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:

- Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.

- Redistributions in binary form must reproduce the above copyright
notice, this list of conditions and the following disclaimer in the
documentation and/or other materials provided with the distribution.

- Neither the name of the Xiph.org Foundation nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
``AS IS'' AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED.  IN NO EVENT SHALL THE FOUNDATION OR
CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```
