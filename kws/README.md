# hm-kws — streaming keyword-spotter sidecar (D/T4)

A single-purpose process that turns the firmware's post-AEC audio into keyword
events. It exists because the sherpa-onnx release CLIs only decode WAV files,
while the firmware owns the audio device — so live spotting needs something
that accepts PCM on a pipe.

```
firmware capture thread
  └─ 20 ms slices of the post-AEC mono block ──stdin──▶ hm-kws
                                                         │ sherpa-onnx
                                                         │ streaming zipformer
  ┌──────────── one JSON line per event ◀────stdout──────┘
  └─ GatewayFrame::Keyword (fact) ──north──▶ core decides whether to stop
```

The gateway reports; the core decides — for every word EXCEPT the deployed
retreat set. Those cut the audio LOCALLY first (contract v0.5 local exit, the
only local audio action the KWS has; physical mute, volume and link teardown
are separate local behaviors that never went through the spotter): hit → both
channels flushed (≤300 ms from the hit, measured at the hardware flush), then
`LocalExitFlushed` is sent north strictly before the retreat `Keyword` fact
(when playback is active; idle retreat hits emit `Keyword` immediately with no
flush), and the SESSION itself is still closed only by the core. A false
WAKE-word positive therefore never stops or
starts anything on its own; a false retreat-word positive costs one silence,
never a semantics execution.

## Parent watchdog (2026-12-05)

`run.sh` forks a small POSIX-sh watcher right before it `exec`s `hm-kws` (the
fork survives the exec: it is a separate process). It watches the gateway pid
that spawned the launcher and kills the driver once that pid is gone. A
healthy driver exits by itself via stdin EOF when the gateway dies; the
watchdog exists for what does not self-terminate — launcher scripts that
never read stdin (the test fixtures: six `/bin/sh .../kws/run.sh` orphans
under pid 1, 2026-12-05) and drivers wedged so they no longer act on EOF
(the 2026-11-14 muted-device `read()` class) — and for the SIGKILL / panic /
abandonment cases where nobody signals the driver at all.

- The watcher releases stdin/stdout/stderr, so it never holds the gateway's
  event pipe open past the driver's death; the stdin/stdout feeding contract
  is unchanged.
- It exits by itself as soon as the driver is gone, so a deploy reload never
  accumulates stray watchers. It also treats zombie parents (`kill -0` still
  answers them) and recycled parent pids (process-name snapshot compare) as
  dead, skipping those checks wherever the platform cannot answer (no
  `/proc`, BusyBox `ps` rejects `-p`).
- Knobs, all validated as whole numbers with the default substituted
  otherwise (a bad or zero tick cannot hot-spin the watcher):
  `HM_KWS_WATCHDOG_FIRST_TICK` (default 1s, the first re-check),
  `HM_KWS_WATCHDOG_TICK` (default 5s, the steady-state poll) and
  `HM_KWS_WATCHDOG_GRACE` (default 2s, the SIGTERM → SIGKILL escalation
  window, polled at 1 s steps so the wait ends within ~1 s of the driver's
  actual death).
- INVARIANT: watchdog plumbing can never prevent driver start — if the
  parent pid cannot be determined (unset/zero/non-numeric `PPID` and no
  `/proc/$$/stat`), the watcher is skipped and the driver is `exec`'d
  directly.

The block between the `hm-kws parent watchdog: BEGIN/END` markers in
`run.sh` is canonical: `deploy/lx06/kws-run.sh` mirrors it byte-for-byte
(both checked by `tools/kws_watchdog_test.sh`) and the Rust contract-test
fixtures extract it verbatim, so the fixture watchdog can never diverge
from production.

## Build

```bash
# 1) official runtime (shared CPU build, aarch64, glibc)
gh release download v1.12.15 --repo k2-fsa/sherpa-onnx \
  --pattern 'sherpa-onnx-v1.12.15-linux-aarch64-shared-cpu.tar.bz2'
tar xjf sherpa-onnx-v1.12.15-linux-aarch64-shared-cpu.tar.bz2

# 2) driver (zig cc is the project's cross toolchain)
SHERPA_PKG=./sherpa-onnx-v1.12.15-linux-aarch64-shared-cpu ./build.sh
```

Output `hm-kws` is a ~31 KB aarch64-linux-gnu ELF. The shipped libraries only
require GLIBC_2.17; emOS has no `/lib/ld-linux-aarch64.so.1`, so it runs under
the bundled Debian loader (same trick as the KWS spike, 2026-11-10).

## Runtime layout on the device

```
/data/local/tmp/hm-kws/
  hm-kws  ld-linux-aarch64.so.1  libc.so.6  libm.so.6  libpthread.so.0
  libdl.so.2  librt.so.1  libgcc_s.so.1  libstdc++.so.6
  libsherpa-onnx-c-api.so  libonnxruntime.so
  model/{encoder…chunk-16…int8.onnx, decoder…onnx, joiner…int8.onnx, tokens.txt}
  kw.txt      # n ǐ h ǎo g āo d á @你好高达
  run.sh      # exec loader --library-path . ./hm-kws … (canonical script: kws/run.sh)
```

~25 MB on /data. The firmware spawns `run.sh` with `KWS_CPU` (default 3) and
supervises it: 1/2/5/10/30 s backoff, a >60 s healthy run resets the schedule.
Every state change goes north as `kws_report`, so "keyword interruption is
unavailable" is a fact the console can show, never a silent assumption.

## Interface

stdin: raw S16LE mono 16 kHz, any block size (the firmware feeds 20 ms slices —
feeding at the 80 ms uplink cadence would add up to 80 ms of dead time to every
interruption).

stdout, one JSON object per line:

| event | fields |
|---|---|
| `ready` | `load_ms`, `threshold`, `score`, `l2_threshold`, `l2_score`, `kws_gain`, `trailing_blanks`, `threads`, `cpu`, `vad`, `vad_gain` |
| `keyword` | `keyword`, `fed_samples`, `fed_ms`, `last_token_s`, `lag_ms`, `wake_dur_ms`, `max_gap_ms`, `tier`, `l2_passed`, `l2_ms`, `wall_ms`, `n` |
| `exit` | `fed_samples`, `detections`, `vad_misses`, `vad_audible_misses`, `uptime_ms` |
| `error` | `stage` (`load`/`stream`/`keywords`) |

Exit codes: 0 = stdin EOF, SIGTERM or `--version`; 2 = model/stream failure, **or an
unknown option / bad argument** (before anything is read).

`fed_ms` is the stream position at detection (useful for diagnostics).
`last_token_s` comes from the model's own token timestamps and is **not**
reliable on this stream (it reports 0.84 s where the acoustic phrase ends at
2.5 s) — do not use it for latency claims. `detect_ms` was removed on
2026-11-15 for the same reason. Real latency is measured
off the firmware's aligned pre/post measurement tracks
(`tools/kws_latency_report.py`).

## Options the launcher negotiates

`hm-kws --version` prints `hm-kws <Cargo.toml version> caps=<capabilities>` and
exits 0 (`caps` is `kws-gain` today). Both launchers — `kws/run.sh` on Dot2 and
`deploy/lx06/kws-run.sh` — ask it before passing `--kws-gain`, because a driver
built before that flag rejects unknown options with exit 2 and the supervisor
would restart-loop it:

- Dot2 never passes `--kws-gain` unless `HM_KWS_GAIN` is set to something other
  than `1` (the driver default `1.0` is an exact passthrough).
- LX06 asks for `2.5` (override: `HM_KWS_GAIN`). With an older driver it runs at
  unity gain and says so on stderr; the gateway repeats it in `kws_report.detail`.

`--vad-miss-rms-dbfs` (default `-50.0`) gates the `[kws] vad_miss` diagnostic: a
speech segment of at least 300 ms — by sample count, so it also fires offline —
that ends without a hit is logged only when the RMS the model consumed is at or
above the threshold (`class=audible`). `exit` reports `vad_misses` and
`vad_audible_misses` separately.

Pack-time gate: `kws/check.sh <repo> <launcher> <driver> [--require-provenance]`
refuses a driver that lacks any option its launcher passes, or whose
`<driver>.build.json` (written by `kws/build.sh`) does not match `kws/driver.c`.
`kws/assemble.sh` and `tools/pack_lx06_bundle.sh` both call it. `tools/kws_driver_test.sh`
compiles `kws/driver.c` against `kws/stub_sherpa.c` and smoke-runs it in CI.
