# voxbench

Cross-platform ASR evaluation workbench. `voxbench` benchmarks speech
recognition engines with process-isolated adapters, transparent text
normalization, token-level alignment diffs, and streaming-quality metrics that
plain WER cannot see. Open source: Apache-2.0 core, with the TinyASR bridge
isolated as a separate GPL-3.0 subprocess (see [License](#license)).

![CI](https://github.com/lambeta/voxbench/actions/workflows/ci.yml/badge.svg)

**Quickstart** — clone, then run the built-in mock benchmark in under a
minute (no models, no Python, works on Linux/macOS/Windows):

```sh
cargo run --release -- run --config configs/ci-mock.toml
# open runs/ci-mock/report.html
```

## Why

**Streaming seams leak words.** A real streaming session can occasionally drop
a tiny word at a sentence boundary — during measurement with TinyASR, a 0.04 s
English *"It"* fell between one commit ending `...megabytes.` and the next
starting `Runs...`, and the finish-time paragraph rebuild did not bring it
back either. Offline full-context passes produced clean text. Plain WER
against ground truth cannot tell *where* the loss happened; voxbench's
**Streaming vs Offline divergence** metric compares the streaming output
against the *same engine's* offline output, so seam losses like the missing
`It` show up directly — and every one is inspectable in the HTML report's
per-utterance diff.

**Algorithmic latency ≠ CPU speed.** Commit lag and partial flicker are
computed from `t_audio` (the audio position, in seconds, that had been pushed
when an event fired), not from wall time. They describe the *algorithm*, so
they are comparable across a phone and a workstation. Decode RTF and
x-realtime are reported separately as machine-dependent performance numbers.

**Normalization is part of the score.** TinyASR says `2026` where a reference
textbook says `twenty twenty six`. voxbench applies symmetric, documented,
deterministic normalization (including year-style number phrases) so those
differences do not masquerade as WER errors — and the report states exactly
which normalizer produced every number.

**Engines are warm subprocesses, not library calls.** Every real engine runs
in its own long-lived child process speaking a tiny line protocol. A crashed
or incompatible engine cannot corrupt the harness, engines written in any
language plug in without touching Rust, and the GPL-3.0 TinyASR bridge never
touches the Apache-2.0 core at link time.

## Architecture

```
                 voxbench (Rust core, Apache-2.0)
  ┌──────────────────────────────────────────────────────────┐
  │ config → manifest → runner → align/metrics → report      │
  │ mock engine (built-in, deterministic, for tests/CI)      │
  └───────┬───────────────────────┬──────────────────────────┘
          │ spawn once, stdio     │ spawn once, stdio
  ┌───────┴─────────┐     ┌───────┴──────────────────────────┐
  │ tinyasr_bridge  │     │ any `jsonl` adapter               │
  │ (C, GPL-3.0,    │     │ (Python/C++/Go/...): faster-      │
  │  separate dir)  │     │  whisper, OpenAI API, FunASR, ... │
  └───────┬─────────┘     └──────────────────────────────────┘
          │ dlopen/link-free: only pipes
  ┌───────┴─────────┐
  │ libtinyasr.a    │  (never linked into the Rust core)
  └─────────────────┘
```

## Quickstart

```sh
# 1. mock benchmark — runs immediately, no models, no Python
cargo run --release -- run --config configs/ci-mock.toml
# open runs/ci-mock/report.html

# 2. tests
cargo test

# 3. real engine (TinyASR) smoke
git clone https://github.com/<your>/tinyasr && cd tinyasr && cargo build --release --features c-api
export TINYASR_MODEL_DIR=$PWD/models          # decompressed .tzf + silero_vad.onnx + tinypar.tpar
cd /path/to/voxbench
make -C adapters/tinyasr-c TINYASR_DIR=/path/to/tinyasr
./scripts/gen-smoke-data.sh                   # macOS: say + afconvert -> smoke WAVs
cargo run --release -- run --config configs/smoke-tinyasr.toml
```

`configs/smoke-tinyasr.toml` uses `${TINYASR_MODEL_DIR}` expansion; an unset
variable fails with a clear error telling you to set it.

## Regression gating in CI

```sh
voxbench compare baseline.json candidate.json --max-wer-delta 0.5
```

Compares the per (engine, dataset) offline micro error rate in percentage
points. Exits 1 with a printed table when any pair regresses beyond the
threshold or goes missing; exits 0 with `OK` otherwise. CI runs the mock
bench on Linux/macOS/Windows and checks both directions.

## Engine × dataset selection and error honesty

Engines may declare `datasets = ["smoke-zh"]` and/or `langs = ["zh", "en"]`
allowlists; excluded pairs are never scheduled (no summary rows, chart
entries, or per-utterance error rows — just a skipped-pair footnote). A
scheduled pair whose every utterance errors makes `voxbench run` exit non-zero
with a printed banner, and partial errors are counted in the summary `Err`
column — a misconfigured engine cannot produce a deceptively green run.

CER uses mixed CJK tokenization: each CJK character is one unit and each
maximal `[a-z0-9]+` run is one unit, so `Telegram` → `Philigram` inside
Chinese text is exactly one substitution, not eight letter errors.

## Writing your own engine adapter

Implement the `jsonl` protocol (one init handshake, then one line per
utterance) in any language — see
[`adapters/python/README.md`](adapters/python/README.md) for a 30-line
skeleton and ready-made `faster_whisper` / OpenAI-compatible adapters.
Protocol details: [`docs/PROTOCOL.md`](docs/PROTOCOL.md).

## Outputs

Every run writes to `--out <dir>` (default `runs/<bench-name>`):

- `report.html` — fully self-contained (inline CSS/SVG/JS, no CDN): sortable
  summary, engine×dataset error bars, RTF chart, streaming-divergence chart,
  per-utterance aligned diffs (match / substitution / deletion / insertion),
  and expandable streaming rows showing stream text and the offline→stream
  diff so seam drops are directly visible.
- `results.json` — full structured results (config snapshot, environment,
  aggregates, per-utterance raw + normalized texts, S/D/I, timings, streaming
  metrics, errors) with deterministic key names for `compare`.
- `summary.csv` — one flat row per engine×dataset aggregate.

## License

- **Rust core** (everything except `adapters/tinyasr-c/`): Apache-2.0.
- **`adapters/tinyasr-c/`** (the TinyASR bridge): GPL-3.0, kept as a separate
  subprocess so the core stays Apache-2.0. See
  [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
- **Engines/models you plug in** keep their own licenses; voxbench never
  bundles model weights.

Chinese documentation: [README.zh-CN.md](README.zh-CN.md).
