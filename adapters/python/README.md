# voxbench Python / external adapters

Any program that speaks the voxbench `jsonl` line protocol on stdio can be an
engine. This directory ships ready-made adapters; the protocol is documented
precisely in [`../../docs/PROTOCOL.md`](../../docs/PROTOCOL.md).

## The protocol in 30 lines

Your program reads JSON lines from stdin and writes JSON lines to stdout.
Human-readable output goes to **stderr** only.

```python
import json, sys

# 1. the core always sends an init object first; reply ready when loaded
init = json.loads(sys.stdin.readline())
cfg = init.get("config") or {}
# ... load your model here (use cfg for model size / device / ...) ...
sys.stdout.write(json.dumps({"ready": True, "load_ms": 123}) + "\n"); sys.stdout.flush()

# 2. one request per line, one reply per request
for line in sys.stdin:
    req = json.loads(line)
    # req = {"audio_path": "/abs/x.wav", "lang": "en", "mode": "offline"|"stream", "context": null}
    text = transcribe(req["audio_path"])          # your engine here
    sys.stdout.write(json.dumps({"text": text, "decode_seconds": 0.42}) + "\n")
    sys.stdout.flush()
```

That is the whole protocol. Reply `{"error": "..."}` to fail one utterance
cleanly; exit when stdin closes.

- `mode` tells you which pass the harness wants. If you only support offline
  transcription, answer both modes with your best full-utterance text.
- Optional reply fields: `decode_seconds` (measured), and for streaming
  engines `events: [{"t_audio": <audio seconds pushed so far>, "events": [...]}]`
  with raw engine events (commit/partial/replace word objects), which enables
  commit-lag and flicker metrics.

## Using an adapter

```toml
[[engines]]
name = "whisper-small"
type = "jsonl"
command = ["python3", "adapters/python/faster_whisper_adapter.py"]
timeout_seconds = 600
# every extra key here is forwarded to the adapter as its init config:
model_size = "small"
device = "cpu"
compute_type = "int8"
```

Any language works: Python, C++, Go, Node — anything that can read/write
lines. To plug in FunASR, SenseVoice, Qwen3-ASR, sherpa-onnx, etc., wrap their
Python API in the loop above (see `faster_whisper_adapter.py` for a complete
example, and `openai_api_adapter.py` for a zero-dependency HTTP example).

## Adapters here

| file | deps | notes |
| --- | --- | --- |
| `faster_whisper_adapter.py` | `faster-whisper` (lazy import) | local Whisper via CTranslate2 |
| `openai_api_adapter.py` | stdlib only | OpenAI-compatible `/v1/audio/transcriptions` |

Imports are lazy: repo tests never need these packages installed.
