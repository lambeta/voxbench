#!/usr/bin/env python3
"""Fake jsonl adapter used by voxbench integration tests.

Speaks the voxbench jsonl adapter protocol on stdio:
  1. first line: {"cmd":"init","config":{...}} -> replies {"ready":true,"load_ms":5}
  2. utterance lines: {"audio_path","lang","mode"} -> replies {"text":...}

Special audio_path markers (for error-path tests):
  * contains "warn"   -> prints a non-JSON line to stdout before answering
  * contains "slow"   -> sleeps 3 s before answering (timeout tests)
  * contains "crash"  -> exits without answering
"""
import json
import sys
import time


def main() -> int:
    init = sys.stdin.readline()
    if not init:
        return 0
    req = json.loads(init)
    assert req.get("cmd") == "init", req
    sys.stdout.write(json.dumps({"ready": True, "load_ms": 5}) + "\n")
    sys.stdout.flush()

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        req = json.loads(line)
        audio = req.get("audio_path") or ""
        lang = req.get("lang") or "?"
        mode = req.get("mode") or "?"
        if "warn" in audio:
            print("I am a chatty adapter that forgets to use stderr", flush=True)
        if "slow" in audio:
            time.sleep(3)
        if "crash" in audio:
            sys.exit(3)
        if "adapterror" in audio:
            sys.stdout.write(json.dumps({"error": "synthetic adapter failure"}) + "\n")
        elif mode == "stream":
            sys.stdout.write(json.dumps({
                "text": f"fake-{lang}-stream",
                "decode_seconds": 0.02,
                "events": [
                    {"t_audio": 0.5, "events": [
                        {"type": "partial", "open": [{"text": "fake", "start": 0.0, "end": 0.4}], "tail": []}
                    ]},
                    {"t_audio": 1.0, "events": [
                        {"type": "commit", "words": [{"text": "fake", "start": 0.0, "end": 0.9}]}
                    ]},
                ],
            }) + "\n")
        else:
            sys.stdout.write(json.dumps({
                "text": f"fake-{lang}-offline",
                "decode_seconds": 0.01,
            }) + "\n")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
