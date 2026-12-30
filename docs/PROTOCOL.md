# voxbench protocols and metric definitions

This document is the normative reference for adapter protocols, the manifest
schema, text normalization, and every metric voxbench computes.

## 1. `tinyasr_c` adapter protocol (TSV bridge)

The bridge (`adapters/tinyasr-c/`) is spawned once per engine:

```
tinyasr_bridge --model a.tzf [--model b.tzf] --vad silero_vad.onnx [--para tinypar.tpar] [--threads N]
```

- Startup: loads every model, then prints exactly one line to stdout:
  `{"ready":true,"load_ms":<float ms>,"models":<n>}` and flushes.
  Nothing else may ever be printed to stdout (diagnostics go to stderr).
- Requests: one line per utterance on stdin, tab-separated:
  `<lang>\t<mode>\t<wav_path>\n` with `mode ∈ {offline, stream, both}`.
  The bridge picks the first loaded model that supports `<lang>` (exact
  case-insensitive code match, then prefix-before-`-` match).
- Responses: one JSON line per request.

```json
{"offline": {"text": "...", "decode_seconds": 0.045, "audio_seconds": 3.05},
 "stream":  {"text": "...", "decode_seconds": 0.26, "audio_seconds": 3.05,
             "events": [{"t_audio": 0.64, "events": [<raw tinyasr JSON array>]}, ...]}}
```

or `{"error":"..."}` (missing language model, bad WAV, ...).

`stream.events` has one entry per `tinyasr_session_push`/`finish` call, in
order; `t_audio` is the cumulative audio seconds pushed **after** that call.
`decode_seconds` for streaming is the sum of wall time inside push/finish
calls; for offline it is the wall time from the first push to the final drain.
TinyASR's own JSON arrays are embedded raw; only bridge-produced strings are
escaped. WAV input must be 16 kHz mono 16-bit PCM; RIFF chunks are walked.

## 2. `jsonl` adapter protocol (any language)

The child is spawned once per (engine, dataset, run):

```
command = ["python3", "adapters/python/faster_whisper_adapter.py", ...]
```

1. **Init handshake.** The core always sends one line first:
   `{"cmd":"init","config":{...}}` where `config` carries every extra
   `[[engines]]` key (model size, device, endpoint, ...). The adapter replies
   with one line `{"ready":true}` (optionally `"load_ms":<ms>`); startup time
   is measured spawn→ready. A reply with `"ready":false` or a timeout aborts
   the run with a clear error.
2. **Utterances.** The core writes one JSON line per utterance and flushes:
   `{"audio_path": "<abs path>", "lang": "<code>", "mode": "offline"|"stream", "context": null|"<hotwords>"}`.
3. **Replies.** The adapter replies with one JSON line containing `"text"`
   (or `"error"`). Optional fields: `"decode_seconds"`, and for streaming
   `"events"` in the same shape as the bridge protocol. Non-JSON stdout lines
   are skipped with a warning (counted); adapters must log to stderr.
4. **Timeouts.** Each reply must arrive within `timeout_seconds` (default
   300); otherwise the utterance is an error and the run fails fast.
5. **EOF.** When the core closes stdin the adapter exits (code 0); the core
   kills the child if it lingers.

## 3. `mock` adapter (built-in)

Deterministic synthetic engine for testing the harness (CI, report
rendering, metric plumbing). Never report mock numbers as real model scores.
Fields: `error_rate` (0..1, substitution+deletion probability),
`wer_insertions` (0..1 per-token insertion probability), `seed`,
`streaming_drop_words` (probability of dropping a chunk-boundary word in
stream mode, simulating seam drops), `fixed_decode_ms`. Seeded xorshift64
PRNG — identical output on every platform. The mock may skip the audio file
when `audio_seconds` is present in the manifest.

## 4. Dataset manifest (JSONL)

One utterance per line:

```json
{"id": "utt_1", "audio_path": "audio/utt_1.wav", "text": "ground truth", "lang": "en", "audio_seconds": 12.3}
```

- `audio_path` (optional for mock-with-`audio_seconds`) resolves relative to
  the manifest's directory.
- `audio_seconds` is optional; when absent it is read from the WAV header
  (`data` chunk bytes ÷ byte rate), clamped to the bytes actually present.
- `lang` overrides the dataset/engine language for that utterance.
- Config-relative paths (`manifest`, `bridge_bin`, `model_paths`, ...) resolve
  against the **config file's parent directory**. String values support
  `${ENV_VAR}` expansion (unset variables are an error).

## 4b. Engine × dataset selection

Each `[[engines]]` entry may declare:

- `datasets = ["smoke-zh"]` — allowlist of dataset names to run. Unset means
  all datasets.
- `langs = ["zh", "en"]` — allowlist of language codes the engine supports,
  matched against the dataset's effective lang (exact, case-insensitive, or
  prefix before `-`, both directions: `zh` matches `zh-Hans` and vice versa).
  Unset means all languages.

Pairs excluded by either allowlist are **not scheduled**: they produce no
summary rows, no chart entries, and no per-utterance error rows; the report
notes the skipped pair count in a footnote. Pairs that ARE scheduled but
whose every utterance ends in an adapter/engine error make `voxbench run`
print a prominent warning and exit non-zero, so a misconfigured engine cannot
produce a deceptively green run; partial errors are counted in the summary
`Err` column.

## 5. Text normalization

Applied symmetrically to reference and hypothesis.

- `none`: identity.
- `basic_en`: lowercase; remove ASCII punctuation and Unicode punctuation
  blocks U+2000–U+206F, U+3000–U+303F, U+FF00–U+FFEF (covers Chinese
  。，！？；：「」【】《》—…); collapse whitespace; trim.
- `basic_zh` (for CER): lowercase Latin; remove punctuation and **all**
  spaces; keep CJK characters, letters, digits.
- `normalize_numbers = true` (after lowercasing, English only): convert
  cardinal number-word phrases to digits — units 0–19, tens twenty–ninety,
  `hundred/thousand/million/billion`, `and` allowed inside a phrase;
  year-style double chunks join as `YYZZ` when both groups are 20–99
  (`twenty twenty six` → `2026`; `thirty five` → `35`;
  `two hundred and five` → `205`). Parsing is greedy left-to-right and
  all-or-nothing per phrase: anything that does not parse fully is left
  untouched. Rationale: engines render numbers as digits while references
  spell them out; symmetric normalization avoids fake errors.

## 6. Alignment and error metrics

- **Units**: WER aligns whitespace-separated tokens of the normalized
  strings. CER uses standard mixed CJK tokenization: each CJK (non-ASCII-
  alphanumeric) character is one unit, and each maximal run of ASCII letters
  or digits (`[a-z0-9]+`) is ONE unit, so an English word inside Chinese text
  (`Telegram 的语音识别` → `telegram / 的 / 语 / 音 / 识 / 别`) counts as a
  single substitution instead of one error per letter. Whitespace is a
  separator, never a unit.
- **Alignment**: Levenshtein DP with backtrack, deterministic tie-breaking —
  diagonal (match/substitution) first, then deletion, then insertion.
  Produces pairs tagged `Correct(ref=hyp)`, `Sub(ref,hyp)`, `Del(ref)`,
  `Ins(hyp)`.
- **Counts**: S, D, I and N_ref per utterance and summed per run.
- **Micro error rate** = (ΣS + ΣD + ΣI) / ΣN_ref (fraction; shown as %).
- **Macro error rate** = mean of per-utterance rates.
- **S%/D%/I%** = the count divided by ΣN_ref.
- An empty reference scores 0 by convention.

## 7. Streaming metrics

All computed in Rust from the `events` list and based on `t_audio` (audio
seconds pushed), which makes them independent of machine CPU speed.

- **Commit lag (s)** per committed word: `max(0, t_first_commit − word.end)`,
  where `t_first_commit` is the earliest `t_audio` at which the word appeared
  in a `commit`; words first seen in the finish-time `replace` use the finish
  `t_audio`. Reported as mean, p50, p90.
- **Partial flicker**: consecutive non-empty partial strings (join `open` if
  non-empty else `tail`, concatenated with the word rule) are compared with
  word-level Levenshtein; `partial_mean_edit` is the mean edit distance and
  `partial_flicker_per_final_word` divides it by the final streamed word
  count.
- **Streaming vs Offline divergence**: error rate (same metric as the
  dataset) between `stream.text` and the same engine's offline `text`. This
  catches seam word drops that ground-truth WER cannot attribute.
- **Word concatenation rule** (used everywhere words become text):
  whitespace-only words containing `\n` append `\n\n` unless output already
  ends with `\n`; a word after empty output or `\n` appends directly; `join`
  appends directly; otherwise no space when the previous char is a space, the
  token starts with `, . ! ? ; : '` or a CJK char (> U+2E80), or the previous
  char is CJK — a single space otherwise.

## 8. Performance metrics

- `startup_ms` / bridge `load_ms`: process/model load time.
- Model size: sum of configured `model_paths` file sizes.
- **RTF** per utterance = `decode_seconds / audio_seconds`; aggregates as
  mean and median, plus `x_realtime = 1/RTF`.
- `repeats` (default 1): accuracy from the first repeat; per-utterance RTF
  is the median over repeats.
- Peak child RSS (MB), sampled via `ps` on Unix at the end of a run.

## 9. `compare` semantics

`voxbench compare <baseline.json> <candidate.json> [--max-wer-delta <pp>]`
compares the per (engine, dataset) **offline micro error rate in percentage
points**. Exit 1 (with a table) if any candidate value exceeds the baseline
by more than the threshold (default 0.5 pp) or a baseline pair is missing in
the candidate; exit 0 with `OK` otherwise. Improvements never fail.

## 10. Report outputs

- `report.html`: 100% self-contained (inline CSS/SVG/vanilla JS; opens
  offline). Header shows bench, timestamp, OS/CPU/cores, normalizers, repeats
  and a comparability note. Summary table (sortable) per engine×dataset;
  SVG bar charts for offline error rate, RTF, and streaming divergence;
  per-utterance aligned diff table with dataset/engine/text filters and
  expandable streaming rows.
- `results.json`: full structured results with deterministic key names.
- `summary.csv`: one flat row per engine×dataset aggregate.
