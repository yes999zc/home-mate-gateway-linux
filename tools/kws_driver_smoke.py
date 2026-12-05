#!/usr/bin/env python3
"""Hermetic smoke suite for kws/driver.c linked against kws/stub_sherpa.c."""
import argparse
import json
import math
import os
import pathlib
import struct
import subprocess
import tempfile

KNEE = 0.7
HEADROOM = 1.0 - KNEE


def soft_gain_ref(raw: float, gain: float) -> float:
    if gain == 1.0:
        return raw
    y = raw * gain
    ay = abs(y)
    if ay <= KNEE:
        return y
    out = KNEE + HEADROOM * math.tanh((ay - KNEE) / HEADROOM)
    if out > 1.0:
        out = 1.0
    return -out if y < 0.0 else out


def run_driver(bin_path: str, extra_args: list[str], pcm: bytes = b"", env: dict[str, str] | None = None):
    base = [
        bin_path,
        "--tokens", "t",
        "--encoder", "e",
        "--decoder", "d",
        "--joiner", "j",
        "--keywords-file", "k",
    ] + extra_args
    merged_env = os.environ.copy()
    if env:
        merged_env.update(env)
    proc = subprocess.run(base, input=pcm, capture_output=True, env=merged_env, timeout=15)
    return proc.returncode, proc.stdout.decode("utf-8", "replace"), proc.stderr.decode("utf-8", "replace")


def parse_json_lines(stdout: str) -> list[dict]:
    out = []
    for line in stdout.splitlines():
        line = line.strip()
        if line.startswith("{"):
            out.append(json.loads(line))
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--version", required=True)
    args = ap.parse_args()

    # 1. --version capability line
    p = subprocess.run([args.bin, "--version"], capture_output=True, text=True, timeout=10)
    assert p.returncode == 0, f"--version exit {p.returncode}: {p.stderr}"
    expected_ver = f"hm-kws {args.version} caps=kws-gain"
    assert p.stdout.strip() == expected_ver, f"got {p.stdout!r}, want {expected_ver!r}"

    # 2. Unknown option -> exit 2 + stderr message
    rc, _, err = run_driver(args.bin, ["--no-such-option", "1"])
    assert rc == 2, f"unknown option expected exit 2, got {rc}"
    assert "unknown option" in err, f"expected unknown option in stderr: {err!r}"

    # 3. ready JSON kws_gain for default, 2.5, and out-of-range/invalid values
    for extra, want_gain in [
        ([], 1.0),
        (["--kws-gain", "2.5"], 2.5),
        (["--kws-gain", "0"], 1.0),
        (["--kws-gain", "99"], 1.0),
        (["--kws-gain", "abc"], 1.0),
    ]:
        rc, out, err = run_driver(args.bin, extra)
        assert rc == 0, f"{extra}: exit {rc}, stderr={err}"
        evs = parse_json_lines(out)
        ready = [e for e in evs if e.get("event") == "ready"]
        exits = [e for e in evs if e.get("event") == "exit"]
        assert len(ready) == 1, f"{extra}: missing ready event: {evs}"
        assert len(exits) == 1, f"{extra}: missing exit event: {evs}"
        assert abs(ready[0]["kws_gain"] - want_gain) < 1e-6, f"{extra}: got {ready[0]} want {want_gain}"

    # 4. Soft-limiter waveform check (gain 1.0 bit-identical, gain 2.5 matches reference)
    sweep = [int(round(-32768 + i * 65535 / 1279)) for i in range(1280)]
    sweep_pcm = struct.pack(f"<{len(sweep)}h", *sweep)
    with tempfile.TemporaryDirectory() as td:
        dump1 = pathlib.Path(td) / "g1.f32"
        rc, _, err = run_driver(args.bin, ["--kws-gain", "1.0"], pcm=sweep_pcm, env={"HM_KWS_STUB_DUMP": str(dump1)})
        assert rc == 0, f"gain 1.0 failed: {err}"
        got1 = struct.unpack(f"<{len(sweep)}f", dump1.read_bytes())
        for idx, (s16, got) in enumerate(zip(sweep, got1)):
            ref = struct.unpack("<f", struct.pack("<f", s16 / 32768.0))[0]
            assert struct.pack("<f", got) == struct.pack("<f", ref), f"gain=1.0 sample {idx}: {got} != {ref}"

        dump25 = pathlib.Path(td) / "g25.f32"
        rc, _, err = run_driver(args.bin, ["--kws-gain", "2.5"], pcm=sweep_pcm, env={"HM_KWS_STUB_DUMP": str(dump25)})
        assert rc == 0, f"gain 2.5 failed: {err}"
        got25 = struct.unpack(f"<{len(sweep)}f", dump25.read_bytes())
        for idx, (s16, got) in enumerate(zip(sweep, got25)):
            raw = s16 / 32768.0
            ref = soft_gain_ref(raw, 2.5)
            assert abs(got - ref) < 1e-5, f"gain=2.5 sample {idx} (raw={raw}): {got} != {ref}"
            assert -1.0 < got < 1.0, f"gain=2.5 sample {idx} out of (-1, 1): {got}"
            if abs(raw * 2.5) <= KNEE:
                assert abs(got - raw * 2.5) < 1e-5, f"below knee not linear at {idx}"

    # 5. vad_miss: offline sample-count duration + audible threshold gating
    # 6 blocks = 480 ms (>= 300 ms), followed by 2 blocks = 160 ms silence.
    silence = struct.pack("<1280h", *([0] * 1280)) * 2
    # Quiet burst: amp 33 -> raw rms ~ -60 dBFS, kws_gain 2.5 -> -52 dBFS (< -50 dBFS), vad_gain 3.0 -> 0.003 (> 0.001 stub thr)
    quiet_burst = struct.pack("<1280h", *([33, -33] * 640)) * 6
    rc, out, err = run_driver(
        args.bin,
        ["--kws-gain", "2.5", "--vad-model", "stub.onnx", "--vad-miss-rms-dbfs", "-50.0"],
        pcm=quiet_burst + silence,
        env={"HM_KWS_STUB_VAD_RMS": "0.001"},
    )
    assert rc == 0, f"quiet vad_miss failed: {err}"
    assert "vad_miss" not in err, f"quiet burst must not log vad_miss: {err}"
    ex_q = [e for e in parse_json_lines(out) if e.get("event") == "exit"][0]
    assert ex_q["vad_misses"] == 1 and ex_q["vad_audible_misses"] == 0, f"quiet counters wrong: {ex_q}"

    # Loud burst: amp 1638 -> raw rms ~ -26 dBFS, kws_gain 2.5 -> -18 dBFS (>= -50 dBFS)
    loud_burst = struct.pack("<1280h", *([1638, -1638] * 640)) * 6
    rc, out, err = run_driver(
        args.bin,
        ["--kws-gain", "2.5", "--vad-model", "stub.onnx", "--vad-miss-rms-dbfs", "-50.0"],
        pcm=loud_burst + silence,
        env={"HM_KWS_STUB_VAD_RMS": "0.001"},
    )
    assert rc == 0, f"loud vad_miss failed: {err}"
    miss_lines = [ln for ln in err.splitlines() if "vad_miss" in ln]
    assert len(miss_lines) == 1, f"expected 1 vad_miss line, got {miss_lines}"
    assert "class=audible" in miss_lines[0] and "dur=480ms" in miss_lines[0], f"bad vad_miss line: {miss_lines[0]}"
    ex_l = [e for e in parse_json_lines(out) if e.get("event") == "exit"][0]
    assert ex_l["vad_misses"] == 1 and ex_l["vad_audible_misses"] == 1, f"loud counters wrong: {ex_l}"

    print("PASS  kws_driver_smoke: version, unknown-opt, kws_gain, soft-limiter, vad_miss, exit")


if __name__ == "__main__":
    main()
