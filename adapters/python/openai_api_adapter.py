#!/usr/bin/env python3
"""OpenAI-compatible API adapter for the voxbench `jsonl` engine protocol.

Pure Python standard library (urllib.request, uuid, json, os) — no extra
packages. Posts the audio file to `<OPENAI_BASE_URL>/audio/transcriptions`
(multipart/form-data), which works with the OpenAI API and any compatible
endpoint (vLLM, LiteLLM, local wrappers, ...).

Environment:
  OPENAI_BASE_URL  default https://api.openai.com/v1
  OPENAI_API_KEY   required; never printed or included in error messages

Protocol:
  1. {"cmd":"init","config":{...}} -> {"ready":true}
     init config fields: model (default "whisper-1"), temperature (default 0)
  2. {"audio_path","lang","mode","context"} -> {"text":..., "decode_seconds":...}
"""

import json
import os
import sys
import time
import uuid
import urllib.request


def log(msg: str) -> None:
    print(f"openai-api-adapter: {msg}", file=sys.stderr, flush=True)


def transcribe(req: dict, model: str, temperature: float) -> dict:
    base = os.environ.get("OPENAI_BASE_URL", "https://api.openai.com/v1").rstrip("/")
    key = os.environ.get("OPENAI_API_KEY", "")
    if not key:
        return {"error": "OPENAI_API_KEY is not set"}
    path = req["audio_path"]
    boundary = uuid.uuid4().hex
    with open(path, "rb") as f:
        audio = f.read()
    filename = os.path.basename(path) or "audio.wav"

    body = b""
    fields = {
        "model": model,
        "response_format": "json",
        "temperature": str(temperature),
    }
    if req.get("lang"):
        fields["language"] = req["lang"]
    for name, value in fields.items():
        body += (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="{name}"\r\n\r\n'
            f"{value}\r\n"
        ).encode()
    body += (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="file"; filename="{filename}"\r\n'
        f"Content-Type: application/octet-stream\r\n\r\n"
    ).encode()
    body += audio
    body += f"\r\n--{boundary}--\r\n".encode()

    t0 = time.perf_counter()
    request = urllib.request.Request(
        f"{base}/audio/transcriptions",
        data=body,
        headers={
            "Authorization": f"Bearer {key}",
            "Content-Type": f"multipart/form-data; boundary={boundary}",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=600) as resp:
            payload = json.loads(resp.read().decode())
    except Exception as e:  # noqa: BLE001
        return {"error": f"api request failed: {e}"}
    return {"text": (payload.get("text") or "").strip(), "decode_seconds": time.perf_counter() - t0}


def main() -> int:
    init = sys.stdin.readline()
    if not init:
        return 0
    msg = json.loads(init)
    if msg.get("cmd") != "init":
        log("expected init line first")
        return 2
    cfg = msg.get("config") or {}
    model = cfg.get("model", "whisper-1")
    temperature = float(cfg.get("temperature", 0))
    sys.stdout.write(json.dumps({"ready": True}) + "\n")
    sys.stdout.flush()

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        req = json.loads(line)
        resp = transcribe(req, model, temperature)
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    log("stdin closed, exiting")
    return 0


if __name__ == "__main__":
    sys.exit(main())
