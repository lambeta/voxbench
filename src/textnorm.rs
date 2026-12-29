//! Text normalization profiles.
//!
//! - `none`: identity.
//! - `basic_en`: lowercase; strip ASCII + common Unicode punctuation
//!   (U+2000–U+206F general punctuation, U+3000–U+303F CJK punctuation,
//!   U+FF00–U+FFEF fullwidth forms, Chinese 。，！？；：「」【】《》—…); collapse
//!   whitespace; trim.
//! - `basic_zh` (for CER): lowercase Latin, remove punctuation AND all spaces,
//!   keep CJK characters, letters and digits.
//!
//! Optional `normalize_numbers` (applied symmetrically to reference and
//! hypothesis, after lowercasing): converts English cardinal number-word
//! phrases to digits, including year-style double-chunk readings
//! ("twenty twenty six" -> "2026"). TinyASR outputs "2026" for the year while
//! a reference may write "twenty twenty six"; symmetric normalization prevents
//! false WER errors. Parsing is all-or-nothing per phrase: a phrase that does
//! not parse fully is left untouched rather than corrupted.

/// True for punctuation removed by the normalizers: ASCII punctuation plus
/// common Unicode punctuation blocks.
pub fn is_stripped_punct(c: char) -> bool {
    if c.is_ascii_punctuation() {
        return true;
    }
    matches!(c as u32,
        0x2000..=0x206F // general punctuation (quotes, dashes, ellipses, …)
        | 0x3000..=0x303F // CJK punctuation (。、「」【】《》…)
        | 0xFF00..=0xFFEF) // fullwidth forms (，！？：；…)
}

pub fn normalize(text: &str, profile: &str, normalize_numbers: bool) -> String {
    match profile {
        "basic_en" => {
            let mut s: String = text
                .chars()
                .map(|c| c.to_lowercase().next().unwrap_or(c))
                .filter(|&c| !is_stripped_punct(c))
                .collect();
            if normalize_numbers {
                s = normalize_number_words(&s);
            }
            s.split_whitespace().collect::<Vec<_>>().join(" ")
        }
        "basic_zh" => text
            .chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .filter(|&c| !is_stripped_punct(c) && !c.is_whitespace())
            .collect(),
        _ => text.to_string(),
    }
}

fn units(word: &str) -> Option<u64> {
    Some(match word {
        "zero" => 0,
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        _ => return None,
    })
}

fn tens(word: &str) -> Option<u64> {
    Some(match word {
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "seventy" => 70,
        "eighty" => 80,
        "ninety" => 90,
        _ => return None,
    })
}

fn scale(word: &str) -> Option<u64> {
    Some(match word {
        "hundred" => 100,
        "thousand" => 1_000,
        "million" => 1_000_000,
        "billion" => 1_000_000_000,
        _ => return None,
    })
}

fn is_number_word(w: &str) -> bool {
    units(w).is_some() || tens(w).is_some() || scale(w).is_some()
}

/// Parse one segment below a thousand: `[unit hundred] [tens] [unit]`.
/// Rejects ambiguous shapes like two units in a row ("five six") or two tens
/// ("nineteen ninety") so unparseable phrases are left untouched. Returns the
/// value and how many tokens were consumed.
fn parse_segment(toks: &[&str]) -> Option<(u64, usize)> {
    let len = toks.len();
    let mut v: u64 = 0;
    let mut i = 0;
    // "[unit] hundred [tens] [unit]"
    if len >= 2 && units(toks[0]).is_some() && toks[1] == "hundred" {
        v += units(toks[0])? * 100;
        i = 2;
        if i < len {
            if let Some(t) = tens(toks[i]) {
                v += t;
                i += 1;
            }
        }
        if i < len {
            if let Some(u) = units(toks[i]) {
                v += u;
                i += 1;
            }
        }
        return if i == len && v > 0 {
            Some((v, i))
        } else {
            None
        };
    }
    if len == 1 && toks[0] == "hundred" {
        return Some((100, 1));
    }
    // without a leading hundred: "tens [unit]" or a lone unit; two units in a
    // row ("five six") are rejected; a leading unit is also fine when a large
    // scale follows ("two thousand ..."), where it ends the segment
    if i < len {
        if let Some(t) = tens(toks[i]) {
            v += t;
            i += 1;
        } else if len == 1 {
            return units(toks[i]).map(|u| (u, 1));
        } else if units(toks[i]).is_some() && scale(toks[1]).map(|s| s != 100).unwrap_or(false) {
            return units(toks[i]).map(|u| (u, 1));
        } else {
            return None;
        }
    }
    if i < len {
        if let Some(u) = units(toks[i]) {
            v += u;
            i += 1;
        }
    }
    if i == len && (v > 0 || toks.is_empty()) {
        Some((v, i))
    } else {
        None
    }
}

/// Try a year-style double chunk ("twenty twenty six" -> 2026): exactly two
/// tens-based groups in 20..=99 (unit allowed after each tens). Returns the
/// digits and the number of tokens consumed.
fn try_year(toks: &[&str]) -> Option<(String, usize)> {
    if toks.len() < 2 {
        return None;
    }
    let g1 = tens(toks[0])? + toks.get(1).and_then(|w| units(w)).unwrap_or(0);
    let i2 = if units(toks[1]).is_some() { 2 } else { 1 };
    if i2 >= toks.len() {
        return None;
    }
    let g2 = tens(toks[i2])? + toks.get(i2 + 1).and_then(|w| units(w)).unwrap_or(0);
    let i3 = if toks.len() > i2 + 1 && units(toks[i2 + 1]).is_some() {
        i2 + 2
    } else {
        i2 + 1
    };
    if (20..=99).contains(&g1) && (20..=99).contains(&g2) {
        Some((format!("{g1:02}{g2:02}"), i3))
    } else {
        None
    }
}

/// Try a cardinal: `segment (scale segment)*` with strictly descending large
/// scales (billion > million > thousand). Returns the value and tokens used.
fn try_cardinal(toks: &[&str]) -> Option<(u64, usize)> {
    let (seg0, mut i) = parse_segment(toks)?;
    if i == toks.len() {
        return Some((seg0, i));
    }
    // a large scale must follow the first segment ("two thousand ...")
    let sc = scale(toks[i])?;
    if sc == 100 || seg0 > 999 {
        return None;
    }
    let mut value = seg0 * sc;
    let mut last_mag = sc;
    i += 1;
    // optional small segment after the scale
    if i < toks.len() && scale(toks[i]).is_none() {
        let (seg, used) = parse_segment(&toks[i..])?;
        value += seg;
        i += used;
    }
    while i < toks.len() {
        let sc = scale(toks[i])?;
        if sc == 100 || sc <= last_mag {
            return None;
        }
        last_mag = sc;
        i += 1;
        if i >= toks.len() {
            // trailing bare scale
            value += sc;
            break;
        }
        let (seg, used) = parse_segment(&toks[i..])?;
        if seg > 999 {
            return None;
        }
        value += seg * sc;
        i += used;
    }
    Some((value, i))
}

/// Parse a full run of number-word tokens greedily left to right: a year-style
/// double chunk first (so "twenty twenty six thirty five" -> "2026" "35"),
/// then cardinals. Any leftover that does not parse fails the whole run, so
/// callers leave the text untouched rather than corrupting it.
fn parse_run(run: &[&str]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < run.len() {
        if let Some((yy, n)) = try_year(&run[i..]) {
            out.push(yy);
            i += n;
            continue;
        }
        if let Some((v, n)) = try_cardinal(&run[i..]) {
            out.push(v.to_string());
            i += n;
            continue;
        }
        return None;
    }
    Some(out)
}

/// Replace English number-word phrases in whitespace-separated text with
/// digits. Year-style double chunks ("twenty twenty six") become 4-digit
/// years when the run is exactly two 2-digit groups (20–99) with no scale
/// words.
pub fn normalize_number_words(text: &str) -> String {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if !is_number_word(tokens[i]) {
            out.push(tokens[i].to_string());
            i += 1;
            continue;
        }
        // extend the run over number words, merging across a single "and"
        // that sits between two number words
        let mut j = i;
        while j < tokens.len() && (is_number_word(tokens[j]) || tokens[j] == "and") {
            if tokens[j] == "and"
                && (j == i
                    || j + 1 >= tokens.len()
                    || !is_number_word(tokens[j - 1])
                    || !is_number_word(tokens[j + 1]))
            {
                break;
            }
            j += 1;
        }
        let raw_run = &tokens[i..j];
        let run: Vec<&str> = raw_run.iter().filter(|w| **w != "and").copied().collect();
        let replacement = parse_run(&run);
        match replacement {
            Some(digits) => out.extend(digits),
            // unparseable phrases are left untouched, including any "and"
            None => out.extend(raw_run.iter().map(|w| w.to_string())),
        }
        i = j;
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_en_lowercases_strips_punct_collapses_ws() {
        let s = normalize("Hello,   World!  It's a—test…", "basic_en", false);
        assert_eq!(s, "hello world its atest");
    }

    #[test]
    fn basic_en_strips_cjk_punct() {
        let s = normalize("你好，世界！「测试」", "basic_en", false);
        assert_eq!(s, "你好世界测试");
    }

    #[test]
    fn basic_zh_removes_punct_and_spaces() {
        let s = normalize("Hello， 世界！ A B 123", "basic_zh", false);
        assert_eq!(s, "hello世界ab123");
    }

    #[test]
    fn number_year_style() {
        assert_eq!(normalize_number_words("twenty twenty six"), "2026");
        assert_eq!(
            normalize("In twenty twenty six we met", "basic_en", true),
            "in 2026 we met"
        );
    }

    #[test]
    fn number_thirty_five() {
        assert_eq!(normalize_number_words("thirty five"), "35");
        assert_eq!(normalize_number_words("thirty five dollars"), "35 dollars");
    }

    #[test]
    fn number_hundreds_with_and() {
        assert_eq!(normalize_number_words("two hundred and five"), "205");
        assert_eq!(normalize_number_words("one hundred"), "100");
        assert_eq!(normalize_number_words("two thousand twenty six"), "2026");
    }

    #[test]
    fn and_not_surrounded_by_number_words_is_kept() {
        // "and" between non-number words must survive
        assert_eq!(normalize_number_words("rock and roll"), "rock and roll");
        // "five and six" is not a clean cardinal phrase -> left untouched
        assert_eq!(normalize_number_words("five and six"), "five and six");
        // but "and" inside a real number phrase is stripped
        assert_eq!(normalize_number_words("two hundred and five"), "205");
    }

    #[test]
    fn unparseable_phrase_left_untouched() {
        // two tens in a row is not a clean cardinal -> untouched
        assert_eq!(
            normalize_number_words("nineteen ninety nine"),
            "nineteen ninety nine"
        );
        // two units in a row -> untouched
        assert_eq!(normalize_number_words("five six"), "five six");
        assert_eq!(normalize_number_words("hello world"), "hello world");
    }

    #[test]
    fn year_followed_by_cardinal() {
        // regression: two number phrases separated only by punctuation must
        // not merge into one unparseable run
        assert_eq!(
            normalize_number_words("in twenty twenty six thirty five percent of homes"),
            "in 2026 35 percent of homes"
        );
    }

    #[test]
    fn symmetric_normalization_hides_year_mismatch() {
        let r = normalize("the year twenty twenty six", "basic_en", true);
        let h = normalize("the year 2026", "basic_en", true);
        assert_eq!(r, h);
    }
}
