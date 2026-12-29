//! Streaming metrics computed in Rust from raw TinyASR-style event streams,
//! plus the deterministic word-concatenation rule shared with the C bridge.
//!
//! Algorithmic streaming metrics (commit lag, flicker) are based on
//! `t_audio` — the cumulative audio seconds pushed when an event was
//! observed — so they are independent of machine CPU speed.

use serde::Deserialize;

use crate::align;

/// One raw session push result: the events observed after pushing audio that
/// brought the total to `t_audio` seconds.
#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct PushEvents {
    pub t_audio: f64,
    /// raw TinyASR event array for this push
    pub events: serde_json::Value,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub end: f64,
    #[serde(default)]
    pub join: bool,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct StreamEvent {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub words: Option<Vec<Word>>,
    #[serde(default)]
    pub open: Option<Vec<Word>>,
    #[serde(default)]
    pub tail: Option<Vec<Word>>,
}

/// Append words to `out` using the deterministic concatenation rule that
/// works for both zh and en:
/// - whitespace-only words: if they contain `\n` and `out` does not already
///   end with `\n`, append `\n\n`; otherwise skip.
/// - if `out` is empty or ends with `\n`, append directly.
/// - if `join` is true, append directly.
/// - otherwise no space when the previous char is a space, when the current
///   token starts with punctuation (`, . ! ? ; : '`) or a CJK char
///   (> U+2E80), or when the previous char is CJK; otherwise a single space.
pub fn concat_words(out: &mut String, words: &[Word]) {
    for w in words {
        let text = &w.text;
        if text.trim().is_empty() {
            if text.contains('\n') && !out.ends_with('\n') {
                out.push_str("\n\n");
            }
            continue;
        }
        if out.is_empty() || out.ends_with('\n') {
            out.push_str(text);
            continue;
        }
        if w.join {
            out.push_str(text);
            continue;
        }
        let prev = out.chars().last().unwrap();
        let first = text.chars().next().unwrap();
        let starts_punct = matches!(first, ',' | '.' | '!' | '?' | ';' | ':' | '\'');
        let starts_cjk = (first as u32) > 0x2E80;
        let prev_cjk = (prev as u32) > 0x2E80;
        if prev == ' ' || starts_punct || starts_cjk || prev_cjk {
            out.push_str(text);
        } else {
            out.push(' ');
            out.push_str(text);
        }
    }
}

/// Join a partial event's words: `open` if non-empty else `tail`.
pub fn partial_text(event: &StreamEvent) -> String {
    let words = match (&event.open, &event.tail) {
        (Some(open), _) if !open.is_empty() => open,
        (_, Some(tail)) => tail,
        _ => return String::new(),
    };
    let mut out = String::new();
    concat_words(&mut out, words);
    out
}

/// Rebuild final stream text from a full event log: committed words,
/// replaced wholesale when a `replace` event arrives at finish.
pub fn stream_text_from_events(pushes: &[PushEvents]) -> String {
    let mut committed: Vec<Word> = Vec::new();
    for push in pushes {
        let Some(arr) = push.events.as_array() else {
            continue;
        };
        for ev in arr {
            let Ok(ev) = serde_json::from_value::<StreamEvent>(ev.clone()) else {
                continue;
            };
            match ev.kind.as_str() {
                "commit" => {
                    if let Some(words) = ev.words {
                        committed.extend(words);
                    }
                }
                "replace" => {
                    if let Some(words) = ev.words {
                        committed = words;
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = String::new();
    concat_words(&mut out, &committed);
    out
}

/// Extract commit/replace stream events in order with their t_audio.
fn committed_events(pushes: &[PushEvents]) -> Vec<(f64, StreamEvent)> {
    let mut out = Vec::new();
    for push in pushes {
        let Some(arr) = push.events.as_array() else {
            continue;
        };
        for ev in arr {
            let Ok(se) = serde_json::from_value::<StreamEvent>(ev.clone()) else {
                continue;
            };
            if se.kind == "commit" || se.kind == "replace" {
                out.push((push.t_audio, se));
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
pub struct CommitLag {
    pub values: Vec<f64>,
}

impl CommitLag {
    pub fn mean(&self) -> f64 {
        mean(&self.values)
    }
    pub fn p50(&self) -> f64 {
        percentile(&self.values, 0.5)
    }
    pub fn p90(&self) -> f64 {
        percentile(&self.values, 0.9)
    }
}

/// Commit lag (audio seconds) per committed word: for each word position the
/// earliest `t_audio` at which it appeared in a `commit` (a `replace` at
/// finish counts as first-appearance at the finish `t_audio` for words not
/// seen before). lag = max(0, t_first_commit - word.end).
pub fn commit_lag(pushes: &[PushEvents]) -> CommitLag {
    let events = committed_events(pushes);
    let mut lag = CommitLag::default();
    let mut seen: usize = 0; // positions already given a first-commit time
    for (t_audio, ev) in &events {
        let words = match (&ev.words, ev.kind.as_str()) {
            (Some(w), "commit") => w.clone(),
            (Some(w), "replace") => {
                // replace rebuilds everything: words beyond `seen` are new at
                // finish t_audio; earlier positions already have earlier times
                let fresh = w.get(seen..).unwrap_or(&[]).to_vec();
                seen = seen.max(w.len());
                fresh
            }
            _ => continue,
        };
        if ev.kind == "commit" {
            seen += words.len();
        }
        for w in &words {
            if !w.text.trim().is_empty() {
                lag.values.push((t_audio - w.end).max(0.0));
            }
        }
    }
    lag
}

#[derive(Debug, Clone, Default)]
pub struct Flicker {
    /// mean word-level Levenshtein distance between consecutive partials
    pub mean_edit: f64,
    /// number of consecutive partial pairs compared
    #[allow(dead_code)]
    pub count: usize,
}

/// Partial flicker: mean word-level edit distance between consecutive
/// non-empty partial strings.
pub fn partial_flicker(pushes: &[PushEvents]) -> Flicker {
    let mut partials: Vec<String> = Vec::new();
    for push in pushes {
        let Some(arr) = push.events.as_array() else {
            continue;
        };
        for ev in arr {
            let Ok(se) = serde_json::from_value::<StreamEvent>(ev.clone()) else {
                continue;
            };
            if se.kind == "partial" {
                let t = partial_text(&se);
                if !t.is_empty() {
                    partials.push(t);
                }
            }
        }
    }
    let mut total = 0usize;
    let mut pairs = 0usize;
    for pair in partials.windows(2) {
        let (_, c) = align::align_texts(&pair[0], &pair[1], false);
        total += c.substitutions + c.deletions + c.insertions;
        pairs += 1;
    }
    Flicker {
        mean_edit: if pairs > 0 {
            total as f64 / pairs as f64
        } else {
            0.0
        },
        count: pairs,
    }
}

/// flicker normalized per final streamed word count
pub fn flicker_per_final_word(flicker: &Flicker, final_stream_text: &str) -> f64 {
    let n = final_stream_text.split_whitespace().count().max(1);
    flicker.mean_edit / n as f64
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut sorted = v.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn push(t_audio: f64, events: serde_json::Value) -> PushEvents {
        PushEvents { t_audio, events }
    }

    fn word(text: &str, end: f64) -> Word {
        Word {
            text: text.to_string(),
            start: 0.0,
            end,
            join: false,
        }
    }

    #[test]
    fn commit_lag_known_value() {
        // word with end=1.0 first committed at t_audio=1.5 -> lag 0.5
        let pushes = vec![push(
            1.5,
            json!([{"type":"commit","words":[{"text":"hello","start":0.8,"end":1.0}]}]),
        )];
        let lag = commit_lag(&pushes);
        assert_eq!(lag.values.len(), 1);
        assert!((lag.values[0] - 0.5).abs() < 1e-9);
        assert!((lag.p50() - 0.5).abs() < 1e-9);
        assert!((lag.p90() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn commit_lag_clamps_negative() {
        // word committed in the same push it ended in -> lag 0, not negative
        let pushes = vec![push(
            1.0,
            json!([{"type":"commit","words":[{"text":"hi","start":0.9,"end":1.0}]}]),
        )];
        let lag = commit_lag(&pushes);
        assert!((lag.values[0]).abs() < 1e-9);
    }

    #[test]
    fn commit_lag_earliest_commit_wins() {
        let pushes = vec![
            push(
                1.5,
                json!([{"type":"commit","words":[{"text":"a","start":0.0,"end":0.5}]}]),
            ),
            push(
                2.0,
                json!([{"type":"commit","words":[{"text":"a","start":0.0,"end":0.5},{"text":"b","start":1.0,"end":1.4}]}]),
            ),
        ];
        let lag = commit_lag(&pushes);
        // word a: first commit at 1.5, end 0.5 -> 1.0; word b: 2.0 - 1.4 = 0.6
        assert_eq!(lag.values.len(), 3); // a appears in both commits
                                         // a@1.5=1.0, a@2.0=1.5, b@2.0=0.6; p50 of sorted [0.6,1.0,1.5] = 1.0
        assert!((lag.p50() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn replace_at_finish_uses_finish_t_audio() {
        let pushes = vec![
            push(
                2.0,
                json!([{"type":"commit","words":[{"text":"one","start":0.0,"end":0.5}]}]),
            ),
            push(
                3.0,
                json!([{"type":"replace","words":[{"text":"one","start":0.0,"end":0.5},{"text":"two","start":1.0,"end":1.8}]}]),
            ),
        ];
        let lag = commit_lag(&pushes);
        // one: committed at 2.0 -> lag 1.5; two: only appears at finish -> 3.0-1.8=1.2
        assert_eq!(lag.values.len(), 2);
        assert!((lag.values[0] - 1.5).abs() < 1e-9);
        assert!((lag.values[1] - 1.2).abs() < 1e-9);
    }

    #[test]
    fn flicker_mean_edit() {
        // partials: "hello w" -> "hello world" (1 insertion) -> "hello worlds" (1 sub)
        let pushes = vec![
            push(
                0.5,
                json!([{"type":"partial","open":[{"text":"hello","end":0.4},{"text":"w","end":0.5}],"tail":[]}]),
            ),
            push(
                1.0,
                json!([{"type":"partial","open":[{"text":"hello","end":0.4},{"text":"world","end":0.9}],"tail":[]}]),
            ),
            push(
                1.1,
                json!([{"type":"partial","open":[{"text":"hello","end":0.4},{"text":"worlds","end":0.9}],"tail":[]}]),
            ),
        ];
        let f = partial_flicker(&pushes);
        assert_eq!(f.count, 2);
        assert!((f.mean_edit - 1.0).abs() < 1e-9);
        let per = flicker_per_final_word(&f, "hello worlds");
        assert!((per - 1.0 / 2.0).abs() < 1e-9);
    }

    #[test]
    fn flicker_ignores_empty_partials() {
        let pushes = vec![
            push(0.5, json!([{"type":"partial","open":[],"tail":[]}])),
            push(
                1.0,
                json!([{"type":"partial","open":[{"text":"a","end":0.9}],"tail":[]}]),
            ),
        ];
        let f = partial_flicker(&pushes);
        assert_eq!(f.count, 0);
    }

    #[test]
    fn word_concat_english() {
        let mut out = String::new();
        concat_words(
            &mut out,
            &[word("Hello,", 0.4), word("this", 0.8), word("works.", 1.0)],
        );
        assert_eq!(out, "Hello, this works.");
    }

    #[test]
    fn word_concat_cjk_no_spaces() {
        let mut out = String::new();
        concat_words(
            &mut out,
            &[
                Word {
                    text: "你好".into(),
                    start: 0.0,
                    end: 0.5,
                    join: false,
                },
                Word {
                    text: "世界".into(),
                    start: 0.5,
                    end: 1.0,
                    join: true,
                },
            ],
        );
        assert_eq!(out, "你好世界");
    }

    #[test]
    fn word_concat_newline_word() {
        let mut out = String::new();
        concat_words(&mut out, &[word("one", 0.5)]);
        concat_words(
            &mut out,
            &[Word {
                text: "\n".into(),
                start: 0.5,
                end: 0.5,
                join: true,
            }],
        );
        concat_words(&mut out, &[word("two", 1.0)]);
        assert_eq!(out, "one\n\ntwo");
        // a newline word after text appends a blank line; a second one right
        // after a blank line would only stack if the output did not end in \n
        concat_words(
            &mut out,
            &[Word {
                text: "\n".into(),
                start: 1.0,
                end: 1.0,
                join: true,
            }],
        );
        assert_eq!(out, "one\n\ntwo\n\n");
        // back-to-back newline words do not stack: second is skipped
        let mut out2 = String::new();
        concat_words(&mut out2, &[word("a", 0.5)]);
        concat_words(
            &mut out2,
            &[Word {
                text: "\n".into(),
                start: 0.5,
                end: 0.5,
                join: true,
            }],
        );
        concat_words(
            &mut out2,
            &[Word {
                text: "\n".into(),
                start: 0.5,
                end: 0.5,
                join: true,
            }],
        );
        assert_eq!(out2, "a\n\n");
    }

    #[test]
    fn stream_text_rebuild_with_replace() {
        let pushes = vec![
            push(
                1.0,
                json!([{"type":"commit","words":[{"text":"hello","end":0.9}]}]),
            ),
            push(
                2.0,
                json!([{"type":"replace","words":[{"text":"hello","end":0.9},{"text":"world","end":1.8}]}]),
            ),
        ];
        assert_eq!(stream_text_from_events(&pushes), "hello world");
    }
}
