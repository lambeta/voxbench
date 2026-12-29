//! Edit-distance alignment over token (WER) or character (CER) sequences.
//! Deterministic tie-breaking: on equal cost prefer diagonal (match/sub),
//! then deletion, then insertion.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AlignmentTag {
    /// ref token matched hyp token
    Correct,
    /// ref substituted by hyp
    Sub,
    /// ref token missing from hyp
    Del,
    /// hyp token with no ref counterpart
    Ins,
}

#[derive(Debug, Clone, Serialize)]
pub struct AlignedPair {
    pub tag: AlignmentTag,
    pub reference: String,
    pub hypothesis: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ErrorCounts {
    /// number of reference units (words or chars); 0 means empty reference
    pub n_ref: usize,
    pub substitutions: usize,
    pub deletions: usize,
    pub insertions: usize,
}

impl ErrorCounts {
    /// Error rate as a fraction (0..=inf); 0 when the reference is empty.
    pub fn rate(&self) -> f64 {
        if self.n_ref == 0 {
            0.0
        } else {
            (self.substitutions + self.deletions + self.insertions) as f64 / self.n_ref as f64
        }
    }
}

/// Align two sequences and return tagged pairs plus S/D/I counts.
/// `cost_fn` returns Some(cost of diagonal move) or None to forbid matching
/// (used to force substitution cost 1 even for unequal units — always Some(1)).
pub fn align(ref_units: &[String], hyp_units: &[String]) -> (Vec<AlignedPair>, ErrorCounts) {
    let n = ref_units.len();
    let m = hyp_units.len();
    // dp[i][j] = min edits to transform ref[..i] into hyp[..j]
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in 0..=n {
        dp[i][0] = i;
    }
    for j in 0..=m {
        dp[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let sub = dp[i - 1][j - 1]
                + if ref_units[i - 1] == hyp_units[j - 1] {
                    0
                } else {
                    1
                };
            let del = dp[i - 1][j] + 1;
            let ins = dp[i][j - 1] + 1;
            // tie-break: diagonal first, then deletion, then insertion
            dp[i][j] = sub.min(del).min(ins);
        }
    }
    // backtrack from (n, m), emitting operations in reverse
    let mut pairs: Vec<AlignedPair> = Vec::new();
    let mut counts = ErrorCounts {
        n_ref: n,
        ..Default::default()
    };
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 {
            let diag = dp[i - 1][j - 1]
                + if ref_units[i - 1] == hyp_units[j - 1] {
                    0
                } else {
                    1
                };
            if dp[i][j] == diag {
                if ref_units[i - 1] == hyp_units[j - 1] {
                    pairs.push(AlignedPair {
                        tag: AlignmentTag::Correct,
                        reference: ref_units[i - 1].clone(),
                        hypothesis: hyp_units[j - 1].clone(),
                    });
                } else {
                    pairs.push(AlignedPair {
                        tag: AlignmentTag::Sub,
                        reference: ref_units[i - 1].clone(),
                        hypothesis: hyp_units[j - 1].clone(),
                    });
                    counts.substitutions += 1;
                }
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && dp[i][j] == dp[i - 1][j] + 1 {
            pairs.push(AlignedPair {
                tag: AlignmentTag::Del,
                reference: ref_units[i - 1].clone(),
                hypothesis: String::new(),
            });
            counts.deletions += 1;
            i -= 1;
            continue;
        }
        // insertion
        pairs.push(AlignedPair {
            tag: AlignmentTag::Ins,
            reference: String::new(),
            hypothesis: hyp_units[j - 1].clone(),
        });
        counts.insertions += 1;
        j -= 1;
    }
    pairs.reverse();
    (pairs, counts)
}

/// Split normalized text into units: whitespace-separated tokens for WER,
/// individual characters for CER (per config metric).
pub fn units(text: &str, cer: bool) -> Vec<String> {
    if cer {
        text.chars().map(|c| c.to_string()).collect()
    } else {
        text.split_whitespace().map(|s| s.to_string()).collect()
    }
}

/// Convenience: align normalized ref/hyp strings with the given metric.
pub fn align_texts(
    reference: &str,
    hypothesis: &str,
    cer: bool,
) -> (Vec<AlignedPair>, ErrorCounts) {
    let r = units(reference, cer);
    let h = units(hypothesis, cer);
    align(&r, &h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn perfect_match() {
        let (_, c) = align(&s(&["a", "b"]), &s(&["a", "b"]));
        assert_eq!(
            (c.n_ref, c.substitutions, c.deletions, c.insertions),
            (2, 0, 0, 0)
        );
        assert_eq!(c.rate(), 0.0);
    }

    #[test]
    fn counts_sub_del_ins() {
        // ref: a b c d ; hyp: a x c
        let (_, c) = align(&s(&["a", "b", "c", "d"]), &s(&["a", "x", "c"]));
        assert_eq!((c.substitutions, c.deletions, c.insertions), (1, 1, 0));
        assert_eq!(c.rate(), 2.0 / 4.0);
    }

    #[test]
    fn insertion_counted() {
        let (_, c) = align(&s(&["a"]), &s(&["a", "b"]));
        assert_eq!((c.substitutions, c.deletions, c.insertions), (0, 0, 1));
        assert_eq!(c.rate(), 1.0);
    }

    #[test]
    fn empty_reference_is_zero_error() {
        let (_, c) = align(&[], &s(&["a", "b"]));
        assert_eq!(c.rate(), 0.0);
    }

    #[test]
    fn backtrack_tags_deterministic() {
        // classic WER example: ref "a b c" hyp "a x b c" -> one insertion, no sub
        let (pairs, c) = align(&s(&["a", "b", "c"]), &s(&["a", "x", "b", "c"]));
        assert_eq!(c.insertions, 1);
        let tags: Vec<_> = pairs.iter().map(|p| p.tag).collect();
        assert_eq!(
            tags,
            vec![
                AlignmentTag::Correct,
                AlignmentTag::Ins,
                AlignmentTag::Correct,
                AlignmentTag::Correct
            ]
        );
        assert_eq!(pairs[1].hypothesis, "x");
    }

    #[test]
    fn tie_break_prefers_diagonal() {
        // ref "a b" hyp "b": diagonal sub (a->b?) cost path vs delete a + match b
        // dp prefers: del a (1) then match b (1) total 1 deletion -> NOT a sub
        let (pairs, c) = align(&s(&["a", "b"]), &s(&["b"]));
        assert_eq!(c.deletions, 1);
        assert_eq!(c.substitutions, 0);
        assert_eq!(pairs[0].tag, AlignmentTag::Del);
        assert_eq!(pairs[1].tag, AlignmentTag::Correct);
    }

    #[test]
    fn cer_units_are_characters() {
        let u = units("你好ab", true);
        assert_eq!(u, s(&["你", "好", "a", "b"]));
    }

    #[test]
    fn micro_vs_macro_difference() {
        // utterance 1: 1 error / 10 refs = 10%; utterance 2: 1 error / 2 refs = 50%
        // micro = 2/12 = 16.67%, macro = 30%
        let (_, c1) = align(
            &s(&["a", "a", "a", "a", "a", "a", "a", "a", "a", "a"]),
            &s(&["a", "a", "a", "a", "a", "a", "a", "a", "a", "x"]),
        );
        let (_, c2) = align(&s(&["b", "b"]), &s(&["b", "y"]));
        let micro = (c1.substitutions + c2.substitutions) as f64 / (c1.n_ref + c2.n_ref) as f64;
        let macro_ = (c1.rate() + c2.rate()) / 2.0;
        assert!((micro - 2.0 / 12.0).abs() < 1e-9);
        assert!((macro_ - 0.30).abs() < 1e-9);
    }
}
