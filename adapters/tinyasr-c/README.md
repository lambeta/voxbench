# tinyasr_bridge — TinyASR subprocess adapter

GPL-3.0 (see `LICENSE` in this directory). This is a **separate component**:
the Apache-2.0 voxbench core never links TinyASR (GPL-3.0). The core spawns
this binary and talks to it over pipes, which keeps the two licenses apart.

## Build

```sh
make                                  # uses TINYASR_DIR=/tmp/tinyasr-test
make TINYASR_DIR=/path/to/tinyasr     # your TinyASR checkout
make LIBTINYASR=/path/libtinyasr.a    # or override the static library directly
```

Requires a TinyASR static library built with `--features c-api`
(`cargo build --release --features c-api` inside the TinyASR checkout).

## Protocol

```
stdout at startup:  {"ready":true,"load_ms":<ms>,"models":<n>}
stdin per request:  <lang>\t<mode>\t<wav_path>\n        mode = offline|stream|both
stdout per request: {"offline":{...},"stream":{...}}  or  {"error":"..."}
```

- WAV must be 16 kHz mono 16-bit PCM; RIFF chunks are walked (not a fixed header).
- `stream.events` is a list of `{"t_audio": <seconds pushed so far>, "events": <raw tinyasr JSON array>}` — one entry per `tinyasr_session_push`/`finish` call, so streaming metrics (commit lag, flicker) can be computed in audio-time, independent of CPU speed.
- One line of JSON per request; diagnostics go to stderr only.

## Notes

- Multiple `--model` packs are loaded into one process; the language of each
  request selects the first pack that supports it (exact code match, then
  prefix before `-`, case-insensitive — so `zh` resolves to `zh-Hans`).
- `--para` optionally loads a tinypar paragraph-formatting model.
