# Third-party notices

## TinyASR (the engine behind the `tinyasr_c` adapter)

- TinyASR is GPL-3.0 licensed: <https://github.com/k2-fsa/tinyasr>
  (see also <https://www.gnu.org/licenses/gpl-3.0.txt>).
- The voxbench repository contains a bridge component,
  `adapters/tinyasr-c/`, licensed GPL-3.0 (its `LICENSE` file carries the
  full text). The bridge is a **separate component**: it is compiled into its
  own binary and communicates with the Apache-2.0 voxbench core only through
  pipes (line-delimited JSON on stdio). The Rust core does **not** link,
  embed, or derive from TinyASR code, and no TinyASR object code is
  distributed in this repository.
- TinyASR model files (`.tzf`, `silero_vad.onnx`, `tinypar.tpar`) are **not**
  bundled with voxbench and are never committed to this repository. Obtain
  them from the TinyASR project and check its model licensing terms before
  redistributing anything.

## Python adapters (`adapters/python/`)

The example adapters (`faster_whisper_adapter.py`,
`openai_api_adapter.py`) are part of the Apache-2.0 voxbench core. They import
third-party packages (e.g. `faster-whisper`) or call third-party HTTP APIs
(e.g. OpenAI) only when you configure and run them; those packages and
services have their own licenses and terms.

## Models and datasets you plug in

voxbench is a harness: it never ships model weights or datasets, and the
license of anything you evaluate with it remains with that thing's owner.
You are responsible for complying with the licenses of any model weights,
adapters, or datasets you use with voxbench. In particular, non-commercial
model weights must not be redistributed via voxbench manifests or artifacts.

Popular public ASR corpora you might evaluate against (check each dataset
card for the exact terms before use): LibriSpeech, FLEURS, Common Voice,
AISHELL.

## Rust crates

voxbench builds on the Rust crate ecosystem; each dependency has its own
license (MIT/Apache-2.0 and similar). See `Cargo.lock` for the exact versions
resolved in a given build.
