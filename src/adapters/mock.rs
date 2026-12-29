//! Built-in deterministic mock engine. Never reports real model scores — it
//! exists to test the harness itself (metrics, reports, CI) with zero
//! external dependencies. Uses a small xorshift64 PRNG so output is identical
//! across platforms.

use anyhow::Result;

use super::{Adapter, EngineOutput, Mode, ModeOutput, UtteranceInput};
use crate::config::EngineConfig;
use crate::metrics::{PushEvents, Word};

pub struct MockAdapter {
    error_rate: f64,
    wer_insertions: f64,
    seed: u64,
    streaming_drop_words: f64,
    fixed_decode_ms: u64,
}

impl MockAdapter {
    pub fn new(cfg: &EngineConfig) -> Self {
        MockAdapter {
            error_rate: cfg.error_rate.unwrap_or(0.0).clamp(0.0, 1.0),
            wer_insertions: cfg.wer_insertions.unwrap_or(0.0).clamp(0.0, 1.0),
            seed: cfg.seed.unwrap_or(0),
            streaming_drop_words: cfg.streaming_drop_words.unwrap_or(0.0).clamp(0.0, 1.0),
            fixed_decode_ms: cfg.fixed_decode_ms.unwrap_or(0),
        }
    }
}

/// xorshift64* — deterministic, platform independent
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    /// uniform in [0, 1)
    fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn below(&mut self, p: f64) -> bool {
        self.f() < p
    }
}

const INSERT_WORDS: &[&str] = &["uh", "um", "yeah", "okay"];

fn substitute(rng: &mut Rng, word: &str) -> String {
    // mutate one character if possible, else swap in a filler word
    let mut chars: Vec<char> = word.chars().collect();
    if chars.is_empty() {
        return word.to_string();
    }
    let idx = (rng.next() % chars.len() as u64) as usize;
    let c = chars[idx];
    chars[idx] = if c.is_ascii_alphabetic() {
        ((c as u8 - b'a' + 1) % 26 + b'a') as char
    } else {
        'x'
    };
    chars.into_iter().collect()
}

fn make_offline_text(rng: &mut Rng, reference: &str, error_rate: f64, insertions: f64) -> String {
    let mut out: Vec<String> = Vec::new();
    for word in reference.split_whitespace() {
        // deletion
        if error_rate > 0.0 && rng.below(error_rate * 0.34) {
            continue;
        }
        // substitution
        if error_rate > 0.0 && rng.below(error_rate * 0.66) {
            out.push(substitute(rng, word));
        } else {
            out.push(word.to_string());
        }
        // insertion after this word
        if insertions > 0.0 && rng.below(insertions) {
            out.push(INSERT_WORDS[(rng.next() % INSERT_WORDS.len() as u64) as usize].to_string());
        }
    }
    out.join(" ")
}

/// Synthetic stream: commit words in chunks of `chunk_words`, with partial
/// updates that extend the current chunk (to exercise flicker) and occasional
/// seam word drops (streaming_drop_words).
fn make_stream_events(
    rng: &mut Rng,
    reference: &str,
    audio_seconds: f64,
    drop_words: f64,
) -> (String, Vec<PushEvents>) {
    let words: Vec<&str> = reference.split_whitespace().collect();
    let n = words.len().max(1) as f64;
    let mut events: Vec<PushEvents> = Vec::new();
    let mut committed: Vec<String> = Vec::new();
    let chunk_words = 3usize;
    let mut i = 0usize;
    while i < words.len() {
        let mut chunk: Vec<Word> = Vec::new();
        let mut partial: Vec<Word> = Vec::new();
        for (k, w) in words[i..(i + chunk_words).min(words.len())]
            .iter()
            .enumerate()
        {
            let end = ((i + k + 1) as f64 / n * audio_seconds).max(0.01);
            let word = Word {
                text: w.to_string(),
                start: end - 0.05,
                end,
                join: false,
            };
            // a partial that grows within the chunk (flicker)
            partial.push(word.clone());
            let t_partial = (i as f64 + (k + 1) as f64 / (chunk_words as f64))
                / words.len().max(1) as f64
                * audio_seconds;
            events.push(PushEvents {
                t_audio: t_partial,
                events: serde_json::json!([{
                    "type": "partial",
                    "open": partial,
                    "tail": []
                }]),
            });
            // seam drop: streaming loses a tiny word at chunk boundary
            if !(drop_words > 0.0 && k == 0 && i > 0 && rng.below(drop_words)) {
                chunk.push(word);
            }
        }
        let t_commit = ((i + chunk.len()) as f64 / n * audio_seconds).max(0.01);
        committed.extend(chunk.iter().map(|w| w.text.clone()));
        events.push(PushEvents {
            t_audio: t_commit,
            events: serde_json::json!([{ "type": "commit", "words": chunk }]),
        });
        i += chunk_words;
    }
    (committed.join(" "), events)
}

impl Adapter for MockAdapter {
    fn startup_ms(&self) -> f64 {
        0.0
    }

    fn transcribe(&mut self, mode: Mode, utt: &UtteranceInput) -> Result<EngineOutput> {
        // per-utterance seed: engine seed + stable hash of the id, so repeats
        // of the same utterance are identical but utterances differ
        let mut h = self.seed ^ 0x9E3779B97F4A7C15;
        for b in utt.id.as_bytes() {
            h = h.wrapping_mul(0x100000001B3).wrapping_add(*b as u64);
        }
        let mut rng = Rng(h);
        let audio_seconds = utt.audio_seconds.unwrap_or(1.0);
        let decode = self.fixed_decode_ms as f64 / 1000.0;

        let mut out = EngineOutput::default();
        match mode {
            Mode::Offline => {
                out.offline = Some(ModeOutput {
                    text: make_offline_text(
                        &mut rng,
                        &utt.reference,
                        self.error_rate,
                        self.wer_insertions,
                    ),
                    decode_seconds: Some(decode),
                    events: None,
                });
            }
            Mode::Stream => {
                let (text, events) = make_stream_events(
                    &mut rng,
                    &utt.reference,
                    audio_seconds,
                    self.streaming_drop_words,
                );
                out.stream = Some(ModeOutput {
                    text,
                    decode_seconds: Some(decode),
                    events: Some(events),
                });
            }
            Mode::Both => {
                let offline = make_offline_text(
                    &mut rng,
                    &utt.reference,
                    self.error_rate,
                    self.wer_insertions,
                );
                let (text, events) = make_stream_events(
                    &mut rng,
                    &utt.reference,
                    audio_seconds,
                    self.streaming_drop_words,
                );
                out.offline = Some(ModeOutput {
                    text: offline,
                    decode_seconds: Some(decode),
                    events: None,
                });
                out.stream = Some(ModeOutput {
                    text,
                    decode_seconds: Some(decode),
                    events: Some(events),
                });
            }
        }
        Ok(out)
    }

    fn child_pid(&self) -> Option<u32> {
        None
    }

    fn model_bytes(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(seed: u64) -> EngineConfig {
        EngineConfig {
            name: "m".into(),
            engine_type: "mock".into(),
            lang: None,
            lang_override: None,
            datasets: None,
            langs: None,
            bridge_bin: None,
            model_paths: None,
            vad_path: None,
            para_path: None,
            threads: None,
            command: None,
            env: Vec::new(),
            timeout_seconds: None,
            error_rate: Some(0.1),
            wer_insertions: Some(0.02),
            seed: Some(seed),
            streaming_drop_words: Some(0.5),
            fixed_decode_ms: Some(5),
        }
    }

    fn utt(id: &str, text: &str) -> UtteranceInput {
        UtteranceInput {
            id: id.into(),
            audio_path: None,
            audio_seconds: Some(10.0),
            lang: "en".into(),
            reference: text.into(),
        }
    }

    #[test]
    fn deterministic_same_seed() {
        let a = MockAdapter::new(&cfg(7))
            .transcribe(Mode::Both, &utt("u1", "hello world this is a test"));
        let b = MockAdapter::new(&cfg(7))
            .transcribe(Mode::Both, &utt("u1", "hello world this is a test"));
        assert_eq!(format!("{:?}", a.unwrap()), format!("{:?}", b.unwrap()));
    }

    #[test]
    fn different_ids_differ() {
        let mut m = MockAdapter::new(&cfg(7));
        let a = m
            .transcribe(
                Mode::Offline,
                &utt("u1", "the quick brown fox jumps over the lazy dog"),
            )
            .unwrap();
        let b = m
            .transcribe(
                Mode::Offline,
                &utt("u2", "the quick brown fox jumps over the lazy dog"),
            )
            .unwrap();
        // extremely unlikely to match with nonzero error rate
        assert_ne!(a.offline.unwrap().text, b.offline.unwrap().text);
    }

    #[test]
    fn zero_error_rate_reproduces_reference() {
        let mut c = cfg(1);
        c.error_rate = Some(0.0);
        c.wer_insertions = Some(0.0);
        let mut m = MockAdapter::new(&c);
        let out = m
            .transcribe(Mode::Offline, &utt("u1", "clean text here"))
            .unwrap();
        assert_eq!(out.offline.unwrap().text, "clean text here");
    }

    #[test]
    fn stream_mode_drops_words_and_has_events() {
        let mut m = MockAdapter::new(&cfg(3));
        let out = m
            .transcribe(
                Mode::Stream,
                &utt("u1", "one two three four five six seven eight nine ten"),
            )
            .unwrap();
        let s = out.stream.unwrap();
        assert!(s.events.as_ref().unwrap().len() >= 4);
        assert!(s.decode_seconds == Some(0.005));
    }

    #[test]
    fn seam_drops_visible_with_drop_words() {
        // with drop_words = 1.0 every chunk-boundary word vanishes in stream mode
        let mut c = cfg(5);
        c.streaming_drop_words = Some(1.0);
        let mut m = MockAdapter::new(&c);
        let out = m
            .transcribe(Mode::Both, &utt("u1", "aa bb cc dd ee ff gg hh"))
            .unwrap();
        let off = out.offline.unwrap().text;
        let st = out.stream.unwrap().text;
        assert_ne!(off, st);
    }
}
