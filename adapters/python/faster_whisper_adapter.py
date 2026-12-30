#!/usr/bin/env python3
"""faster-whisper adapter for the voxbench `jsonl` engine protocol.

Protocol (line-delimited JSON on stdio; see docs/PROTOCOL.md):
  1. core sends  {"cmd":"init","config":{...}}      -> adapter replies {"ready":true,"load_ms":...}
  2. core sends  {"audio_path","lang","mode","context"}
                                                    -> adapter replies {"text":..., "decode_seconds":...}

Init config fields (all optional): model_size (default "small"), device
(default "cpu"), compute_type (default "int8"), beam_size (default 5).

Imports are lazy: `faster_whisper` is only imported inside the init handler,
so simply having this file around never requires the package. Everything that
is not a protocol reply goes to stderr.
"""

import json
import sys
import time


def log(msg: str) -> None:
    print(f"faster-whisper-adapter: {msg}", file=sys.stderr, flush=True)


def transcribe(model, info, req: dict, beam_size: int) -> dict:
    t0 = time.perf_counter()
    segments, _ = model.transcribe(
        req["audio_path"],
        language=req.get("lang") or None,
        beam_size=beam_size,
        vad_filter=True,
    )
    text = " ".join(seg.text.strip() for seg in segments).strip()
    return {"text": text, "decode_seconds": time.perf_counter() - t0}


def main() -> int:
    model = None
    info = None
    beam_size = 5

    init = sys.stdin.readline()
    if not init:
        return 0
    msg = json.loads(init)
    if msg.get("cmd") != "init":
        log("expected init line first")
        return 2
    cfg = msg.get("config") or {}
    beam_size = int(cfg.get("beam_size", 5))

    t0 = time.perf_counter()
    try:
        # lazy import: only needed when this adapter actually runs
        from faster_whisper import WhisperModel

        model = WhisperModel(
            cfg.get("model_size", "small"),
            device=cfg.get("device", "cpu"),
            compute_type=cfg.get("compute_type", "int8"),
        )
    except Exception as e:  # noqa: BLE001 - report any init failure cleanly
        log(f"init failed: {e}")
        sys.stdout.write(json.dumps({"ready": False, "error": str(e)}) + "\n")
        sys.stdout.flush()
        return 1
    load_ms = (time.perf_counter() - t0) * 1000.0
    sys.stdout.write(json.dumps({"ready": True, "load_ms": load_ms}) + "\n")
    sys.stdout.flush()
    log(f"model loaded in {load_ms:.0f} ms")

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        req = json.loads(line)
        try:
            resp = transcribe(model, info, req, beam_size)
        except Exception as e:  # noqa: BLE001
            log(f"transcribe failed for {req.get('audio_path')}: {e}")
            resp = {"error": str(e)}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    log("stdin closed, exiting")
    return 0


if __name__ == "__main__":
    sys.exit(main())
