//! Benchmark runner: drives engines x datasets, computes metrics, and builds
//! the structured results consumed by the report generator and `compare`.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::adapters::{self, EngineOutput, Mode, UtteranceInput};
use crate::align::{self, ErrorCounts};
use crate::config::{BenchConfig, DatasetConfig, EngineConfig, Metric};
use crate::manifest::{self, ManifestEntry};
use crate::metrics;
use crate::textnorm;
use crate::wav;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvInfo {
    pub os: String,
    pub arch: String,
    pub cpu: String,
    pub cores: usize,
}

pub fn collect_env() -> EnvInfo {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let cpu = std::process::Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| std::env::consts::ARCH.to_string());
    EnvInfo {
        os: format!("{} {}", std::env::consts::OS, os_version()),
        arch: std::env::consts::ARCH.to_string(),
        cpu,
        cores,
    }
}

fn os_version() -> String {
    std::process::Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchResults {
    pub tool: String,
    pub tool_version: String,
    pub bench_name: String,
    pub generated_at: String,
    pub environment: EnvInfo,
    pub config: BenchConfig,
    pub runs: Vec<RunResult>,
    /// engine x dataset pairs that were not scheduled (engine `datasets` /
    /// `langs` allowlists); reported as a footnote, never as rows.
    pub skipped_pairs: Vec<SkippedPair>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkippedPair {
    pub engine: String,
    pub dataset: String,
    pub reason: String,
}

/// Decide whether an engine should run on a dataset, and if not, why.
pub fn skip_reason(engine: &EngineConfig, dataset: &DatasetConfig) -> Option<String> {
    if let Some(allow) = &engine.datasets {
        if !allow.iter().any(|d| d == &dataset.name) {
            return Some(format!(
                "dataset {:?} not in engine's datasets allowlist",
                dataset.name
            ));
        }
    }
    if let Some(langs) = &engine.langs {
        let effective = dataset
            .lang
            .clone()
            .or_else(|| engine.lang.clone())
            .unwrap_or_default();
        let matches = langs.iter().any(|l| lang_matches(l, &effective));
        if !matches {
            return Some(format!(
                "dataset lang {effective:?} not matched by engine's langs {langs:?}"
            ));
        }
    }
    None
}

/// exact (case-insensitive) or prefix-before-`-` lang code match
fn lang_matches(allowed: &str, actual: &str) -> bool {
    if allowed.eq_ignore_ascii_case(actual) {
        return true;
    }
    let allowed_prefix = allowed.split('-').next().unwrap_or(allowed);
    let actual_prefix = actual.split('-').next().unwrap_or(actual);
    allowed_prefix.eq_ignore_ascii_case(actual_prefix)
}

/// Runs whose every utterance errored — a scheduled pair that produced no
/// scores at all. `voxbench run` exits non-zero when any exist, so a
/// misconfigured engine cannot produce a deceptively green run.
pub fn fully_errored_runs(results: &BenchResults) -> Vec<&RunResult> {
    results
        .runs
        .iter()
        .filter(|r| !r.utterances.is_empty() && r.utterances.iter().all(|u| u.error.is_some()))
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub engine: String,
    pub engine_type: String,
    pub dataset: String,
    pub metric: String,
    pub normalizer: String,
    pub normalize_numbers: bool,
    pub lang: String,
    pub startup_ms: f64,
    pub peak_rss_mb: Option<f64>,
    pub model_bytes: Option<u64>,
    pub repeats: usize,
    pub wall_seconds: f64,
    /// number of utterances that ended in an adapter/engine error
    pub error_utterances: usize,
    pub offline: Option<ModeAgg>,
    pub stream: Option<StreamAgg>,
    pub utterances: Vec<UttResult>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModeAgg {
    /// micro error rate in percent
    pub micro_error_pct: f64,
    /// macro (mean of per-utterance rates) in percent
    pub macro_error_pct: f64,
    pub s_pct: f64,
    pub d_pct: f64,
    pub i_pct: f64,
    pub total_ref_units: usize,
    pub total_substitutions: usize,
    pub total_deletions: usize,
    pub total_insertions: usize,
    pub rtf_mean: f64,
    pub rtf_median: f64,
    pub x_realtime_mean: f64,
    pub decode_seconds_total: f64,
    pub audio_seconds_total: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StreamAgg {
    pub micro_error_pct: f64,
    pub macro_error_pct: f64,
    pub s_pct: f64,
    pub d_pct: f64,
    pub i_pct: f64,
    pub total_ref_units: usize,
    /// Streaming vs Offline divergence: error rate between stream text and
    /// the same engine's offline full-context output, in percent.
    pub vs_offline_micro_error_pct: f64,
    /// commit lag in audio seconds (algorithmic, CPU-speed independent)
    pub commit_lag_p50: f64,
    pub commit_lag_p90: f64,
    pub commit_lag_mean: f64,
    /// partial flicker: mean word-level edit distance between consecutive partials
    pub partial_mean_edit: f64,
    pub partial_flicker_per_final_word: f64,
    pub rtf_mean: f64,
    pub rtf_median: f64,
    pub x_realtime_mean: f64,
    pub decode_seconds_total: f64,
    pub audio_seconds_total: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UttResult {
    pub id: String,
    pub audio_seconds: Option<f64>,
    pub error: Option<String>,
    // offline pass (also used as the WER/CER reference row)
    pub ref_text: String,
    pub hyp_text: Option<String>,
    pub norm_ref: String,
    pub norm_hyp: Option<String>,
    pub s: usize,
    pub d: usize,
    pub i: usize,
    pub n_ref: usize,
    pub error_rate_pct: f64,
    pub decode_seconds: Option<f64>,
    pub rtf: Option<f64>,
    pub stream: Option<StreamUtt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamUtt {
    pub text: String,
    pub norm_text: String,
    pub s: usize,
    pub d: usize,
    pub i: usize,
    pub n_ref: usize,
    pub error_rate_pct: f64,
    pub decode_seconds: Option<f64>,
    pub rtf: Option<f64>,
    pub commit_lag_p50: f64,
    pub commit_lag_p90: f64,
    pub commit_lag_mean: f64,
    pub partial_mean_edit: f64,
    pub partial_flicker_per_final_word: f64,
    /// error rate of stream text vs the same engine's offline output (percent)
    pub vs_offline_error_rate_pct: f64,
}

pub fn run_bench(cfg: &BenchConfig) -> Result<BenchResults> {
    let mut results = BenchResults {
        tool: "voxbench".to_string(),
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        bench_name: cfg.name.clone(),
        generated_at: now_iso(),
        environment: collect_env(),
        config: cfg.clone(),
        runs: Vec::new(),
        skipped_pairs: Vec::new(),
    };
    anyhow::ensure!(!cfg.engines.is_empty(), "config has no [[engines]]");
    anyhow::ensure!(!cfg.datasets.is_empty(), "config has no [[datasets]]");
    for engine in &cfg.engines {
        let mut engine_cfg = engine.clone();
        if engine_cfg.threads.is_none() {
            engine_cfg.threads = Some(cfg.threads as u32);
        }
        for dataset in &cfg.datasets {
            if let Some(reason) = skip_reason(&engine_cfg, dataset) {
                results.skipped_pairs.push(SkippedPair {
                    engine: engine.name.clone(),
                    dataset: dataset.name.clone(),
                    reason,
                });
                continue;
            }
            let run = run_one(&engine_cfg, dataset, cfg).with_context(|| {
                format!("engine {:?} x dataset {:?}", engine.name, dataset.name)
            })?;
            results.runs.push(run);
        }
    }
    Ok(results)
}

fn now_iso() -> String {
    // deterministic-format UTC timestamp without extra deps
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_time(secs)
}

fn format_unix_time(secs: u64) -> String {
    let days = secs / 86400;
    let rem = secs % 86400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days as i64);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn run_one(
    engine: &EngineConfig,
    dataset: &DatasetConfig,
    bench: &BenchConfig,
) -> Result<RunResult> {
    let entries = manifest::load_manifest(Path::new(&dataset.manifest))?;
    let manifest_dir = Path::new(&dataset.manifest)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));

    let lang = engine
        .lang_override
        .clone()
        .or_else(|| dataset.lang.clone())
        .or_else(|| engine.lang.clone())
        .context("no language: set dataset.lang or engine.lang (or lang_override)")?;

    let mode = match (bench.modes.offline, bench.modes.streaming) {
        (true, true) => Mode::Both,
        (true, false) => Mode::Offline,
        (false, true) => Mode::Stream,
        (false, false) => {
            anyhow::bail!("bench.modes: at least one of offline/streaming must be true")
        }
    };

    let mut adapter = adapters::build_adapter(engine)?;
    let startup_ms = adapter.startup_ms();
    let wall_start = Instant::now();

    let repeats = bench.repeats.max(1);
    // rtf_samples[utterance_idx] = decode/audio ratios collected over repeats
    let mut rtf_samples: Vec<Vec<f64>> = vec![Vec::new(); entries.len()];
    let mut stream_rtf_samples: Vec<Vec<f64>> = vec![Vec::new(); entries.len()];
    let mut utterances: Vec<UttResult> = Vec::new();

    for repeat in 0..repeats {
        for (idx, entry) in entries.iter().enumerate() {
            let utt_lang = entry.lang.clone().unwrap_or_else(|| lang.clone());
            let input = build_input(engine, &manifest_dir, entry, &utt_lang)?;
            let out: EngineOutput = match adapter.transcribe(mode, &input) {
                Ok(o) => o,
                Err(e) => {
                    if repeat == 0 {
                        utterances.push(error_utt(&input, &entry.text, e.to_string()));
                    }
                    continue;
                }
            };
            if let Some(err) = out.error {
                if repeat == 0 {
                    utterances.push(error_utt(&input, &entry.text, err));
                }
                continue;
            }
            let audio_seconds = input.audio_seconds;
            if let Some(o) = &out.offline {
                if let Some(d) = o.decode_seconds {
                    if let Some(a) = audio_seconds.filter(|a| *a > 0.0) {
                        rtf_samples[idx].push(d / a);
                    }
                }
            }
            if let Some(s) = &out.stream {
                if let Some(d) = s.decode_seconds {
                    if let Some(a) = audio_seconds.filter(|a| *a > 0.0) {
                        stream_rtf_samples[idx].push(d / a);
                    }
                }
            }
            if repeat == 0 {
                utterances.push(score_utt(dataset, &input, &entry.text, &out));
            }
        }
    }

    let peak_rss_mb = adapter.child_pid().and_then(adapters::sample_rss_mb);
    let wall_seconds = wall_start.elapsed().as_secs_f64();

    let error_utterances = utterances.iter().filter(|u| u.error.is_some()).count();
    let mut run = RunResult {
        engine: engine.name.clone(),
        engine_type: engine.engine_type.clone(),
        dataset: dataset.name.clone(),
        metric: dataset.metric.as_str().to_string(),
        normalizer: dataset.normalizer.clone(),
        normalize_numbers: dataset.normalize_numbers,
        lang,
        startup_ms,
        peak_rss_mb,
        model_bytes: adapter.model_bytes(),
        repeats,
        wall_seconds,
        error_utterances,
        offline: None,
        stream: None,
        utterances,
    };
    apply_rtf_medians(&mut run, &rtf_samples, &stream_rtf_samples);
    run.offline = aggregate_offline(&run.utterances);
    run.stream = aggregate_stream(&run.utterances);
    Ok(run)
}

fn build_input(
    engine: &EngineConfig,
    manifest_dir: &Path,
    entry: &ManifestEntry,
    lang: &str,
) -> Result<UtteranceInput> {
    let audio_path = entry.resolved_audio_path(manifest_dir);
    let audio_seconds = match entry.audio_seconds {
        Some(s) => Some(s),
        None => match &audio_path {
            Some(p) if p.exists() => Some(wav::read_wav_info(p)?.duration_seconds()),
            _ => None,
        },
    };
    if audio_path.is_none() && audio_seconds.is_none() {
        anyhow::ensure!(
            engine.engine_type == "mock",
            "utterance {:?} has no audio_path and no audio_seconds",
            entry.id
        );
    }
    Ok(UtteranceInput {
        id: entry
            .id
            .clone()
            .unwrap_or_else(|| entry.audio_path.clone().unwrap_or_default()),
        audio_path: audio_path.map(|p| p.to_string_lossy().to_string()),
        audio_seconds,
        lang: lang.to_string(),
        reference: entry.text.clone(),
    })
}

fn error_utt(input: &UtteranceInput, reference: &str, error: String) -> UttResult {
    UttResult {
        id: input.id.clone(),
        audio_seconds: input.audio_seconds,
        error: Some(error),
        ref_text: reference.to_string(),
        hyp_text: None,
        norm_ref: String::new(),
        norm_hyp: None,
        s: 0,
        d: 0,
        i: 0,
        n_ref: 0,
        error_rate_pct: 0.0,
        decode_seconds: None,
        rtf: None,
        stream: None,
    }
}

fn score_utt(
    dataset: &DatasetConfig,
    input: &UtteranceInput,
    reference: &str,
    out: &EngineOutput,
) -> UttResult {
    let cer = dataset.metric == Metric::Cer;
    let norm_ref = textnorm::normalize(reference, &dataset.normalizer, dataset.normalize_numbers);
    let audio_seconds = input.audio_seconds;

    let (hyp_text, norm_hyp, counts, decode_seconds, rtf) = match &out.offline {
        Some(o) => {
            let norm_hyp =
                textnorm::normalize(&o.text, &dataset.normalizer, dataset.normalize_numbers);
            let (_, c) = align::align_texts(&norm_ref, &norm_hyp, cer);
            let rtf = rtf_of(o.decode_seconds, audio_seconds);
            (
                Some(o.text.clone()),
                Some(norm_hyp),
                c,
                o.decode_seconds,
                rtf,
            )
        }
        None => (None, None, ErrorCounts::default(), None, None),
    };

    let stream = out.stream.as_ref().map(|s| {
        // adapters that only emit events get their text rebuilt by the word
        // concatenation rule
        let text = if s.text.is_empty() {
            s.events
                .as_deref()
                .map(metrics::stream_text_from_events)
                .unwrap_or_default()
        } else {
            s.text.clone()
        };
        let norm_text = textnorm::normalize(&text, &dataset.normalizer, dataset.normalize_numbers);
        let (_, c) = align::align_texts(&norm_ref, &norm_text, cer);
        let lag = s
            .events
            .as_deref()
            .map(metrics::commit_lag)
            .unwrap_or_default();
        let flick = s
            .events
            .as_deref()
            .map(metrics::partial_flicker)
            .unwrap_or_default();
        let vs_offline = match &norm_hyp {
            Some(off) => align::align_texts(off, &norm_text, cer).1.rate() * 100.0,
            None => 0.0,
        };
        let partial_flicker_per_final_word = metrics::flicker_per_final_word(&flick, &text);
        StreamUtt {
            text,
            norm_text,
            s: c.substitutions,
            d: c.deletions,
            i: c.insertions,
            n_ref: c.n_ref,
            error_rate_pct: c.rate() * 100.0,
            decode_seconds: s.decode_seconds,
            rtf: rtf_of(s.decode_seconds, audio_seconds),
            commit_lag_p50: lag.p50(),
            commit_lag_p90: lag.p90(),
            commit_lag_mean: lag.mean(),
            partial_mean_edit: flick.mean_edit,
            partial_flicker_per_final_word,
            vs_offline_error_rate_pct: vs_offline,
        }
    });

    UttResult {
        id: input.id.clone(),
        audio_seconds,
        error: None,
        ref_text: reference.to_string(),
        hyp_text,
        norm_ref,
        norm_hyp,
        s: counts.substitutions,
        d: counts.deletions,
        i: counts.insertions,
        n_ref: counts.n_ref,
        error_rate_pct: counts.rate() * 100.0,
        decode_seconds,
        rtf,
        stream,
    }
}

fn rtf_of(decode: Option<f64>, audio: Option<f64>) -> Option<f64> {
    match (decode, audio) {
        (Some(d), Some(a)) if a > 0.0 => Some(d / a),
        _ => None,
    }
}

fn apply_rtf_medians(
    run: &mut RunResult,
    rtf_samples: &[Vec<f64>],
    stream_rtf_samples: &[Vec<f64>],
) {
    for (idx, u) in run.utterances.iter_mut().enumerate() {
        if let Some(v) = median(rtf_samples.get(idx).map(|v| v.as_slice()).unwrap_or(&[])) {
            u.rtf = Some(v);
        }
        if let (Some(su), Some(v)) = (
            u.stream.as_mut(),
            median(
                stream_rtf_samples
                    .get(idx)
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]),
            ),
        ) {
            su.rtf = Some(v);
        }
    }
}

fn median(v: &[f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(if s.len() % 2 == 1 {
        s[s.len() / 2]
    } else {
        (s[s.len() / 2 - 1] + s[s.len() / 2]) / 2.0
    })
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn aggregate_offline(utts: &[UttResult]) -> Option<ModeAgg> {
    if utts.iter().all(|u| u.hyp_text.is_none()) {
        return None;
    }
    let mut agg = ModeAgg::default();
    let mut per_utt: Vec<f64> = Vec::new();
    let mut rtfs: Vec<f64> = Vec::new();
    for u in utts.iter().filter(|u| u.error.is_none()) {
        agg.total_ref_units += u.n_ref;
        agg.total_substitutions += u.s;
        agg.total_deletions += u.d;
        agg.total_insertions += u.i;
        per_utt.push(u.error_rate_pct);
        agg.decode_seconds_total += u.decode_seconds.unwrap_or(0.0);
        agg.audio_seconds_total += u.audio_seconds.unwrap_or(0.0);
        if let Some(r) = u.rtf {
            rtfs.push(r);
        }
    }
    let micro = micro_pct(
        agg.total_substitutions,
        agg.total_deletions,
        agg.total_insertions,
        agg.total_ref_units,
    );
    agg.micro_error_pct = micro;
    agg.macro_error_pct = mean(&per_utt);
    agg.s_pct = pct_of(agg.total_substitutions, agg.total_ref_units);
    agg.d_pct = pct_of(agg.total_deletions, agg.total_ref_units);
    agg.i_pct = pct_of(agg.total_insertions, agg.total_ref_units);
    agg.rtf_mean = mean(&rtfs);
    agg.rtf_median = median(&rtfs).unwrap_or(0.0);
    agg.x_realtime_mean = if agg.rtf_mean > 0.0 {
        1.0 / agg.rtf_mean
    } else {
        0.0
    };
    Some(agg)
}

fn aggregate_stream(utts: &[UttResult]) -> Option<StreamAgg> {
    let stream_utts: Vec<&StreamUtt> = utts.iter().filter_map(|u| u.stream.as_ref()).collect();
    if stream_utts.is_empty() {
        return None;
    }
    let mut agg = StreamAgg::default();
    let mut per_utt: Vec<f64> = Vec::new();
    let mut vs_offline: Vec<f64> = Vec::new();
    let mut rtfs: Vec<f64> = Vec::new();
    let mut lags: Vec<f64> = Vec::new();
    let mut mut_sub = 0usize;
    let mut mut_del = 0usize;
    let mut mut_ins = 0usize;
    for u in utts.iter().filter(|u| u.error.is_none()) {
        let Some(su) = u.stream.as_ref() else {
            continue;
        };
        agg.total_ref_units += su.n_ref;
        mut_sub += su.s;
        mut_del += su.d;
        mut_ins += su.i;
        per_utt.push(su.error_rate_pct);
        vs_offline.push(su.vs_offline_error_rate_pct);
        agg.decode_seconds_total += su.decode_seconds.unwrap_or(0.0);
        agg.audio_seconds_total += u.audio_seconds.unwrap_or(0.0);
        if let Some(r) = su.rtf {
            rtfs.push(r);
        }
        lags.push(su.commit_lag_p50);
        agg.partial_mean_edit += su.partial_mean_edit;
        agg.partial_flicker_per_final_word += su.partial_flicker_per_final_word;
    }
    agg.micro_error_pct = micro_pct(mut_sub, mut_del, mut_ins, agg.total_ref_units);
    agg.macro_error_pct = mean(&per_utt);
    agg.s_pct = pct_of(mut_sub, agg.total_ref_units);
    agg.d_pct = pct_of(mut_del, agg.total_ref_units);
    agg.i_pct = pct_of(mut_ins, agg.total_ref_units);
    agg.vs_offline_micro_error_pct = mean(&vs_offline);
    let n = stream_utts.len() as f64;
    agg.partial_mean_edit /= n;
    agg.partial_flicker_per_final_word /= n;
    agg.commit_lag_p50 = percentile(&lags, 0.5);
    // p90 across per-utterance p50s keeps aggregation simple and deterministic
    agg.commit_lag_p90 = percentile(&lags, 0.9);
    agg.commit_lag_mean = mean(&lags);
    agg.rtf_mean = mean(&rtfs);
    agg.rtf_median = median(&rtfs).unwrap_or(0.0);
    agg.x_realtime_mean = if agg.rtf_mean > 0.0 {
        1.0 / agg.rtf_mean
    } else {
        0.0
    };
    Some(agg)
}

fn micro_pct(s: usize, d: usize, i: usize, n_ref: usize) -> f64 {
    if n_ref == 0 {
        0.0
    } else {
        (s + d + i) as f64 / n_ref as f64 * 100.0
    }
}

fn pct_of(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 / whole as f64 * 100.0
    }
}

fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((s.len() - 1) as f64 * p).round() as usize;
    s[idx.min(s.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DatasetConfig, Metric, Modes};

    fn engine(
        name: &str,
        datasets: Option<Vec<String>>,
        langs: Option<Vec<String>>,
    ) -> EngineConfig {
        EngineConfig {
            name: name.into(),
            engine_type: "mock".into(),
            lang: None,
            lang_override: None,
            datasets,
            langs,
            bridge_bin: None,
            model_paths: None,
            vad_path: None,
            para_path: None,
            threads: None,
            command: None,
            env: Vec::new(),
            timeout_seconds: None,
            error_rate: None,
            wer_insertions: None,
            seed: None,
            streaming_drop_words: None,
            fixed_decode_ms: None,
        }
    }

    fn dataset(name: &str, lang: Option<&str>) -> DatasetConfig {
        DatasetConfig {
            name: name.into(),
            manifest: "x.jsonl".into(),
            metric: Metric::Wer,
            normalizer: "basic_en".into(),
            normalize_numbers: false,
            lang: lang.map(|l| l.into()),
        }
    }

    #[test]
    fn no_allowlists_means_run_everything() {
        let e = engine("e", None, None);
        assert!(skip_reason(&e, &dataset("d1", Some("zh"))).is_none());
        assert!(skip_reason(&e, &dataset("d2", Some("en"))).is_none());
    }

    #[test]
    fn datasets_allowlist_filters_pairs() {
        let e = engine("e", Some(vec!["smoke-zh".into()]), None);
        assert!(skip_reason(&e, &dataset("smoke-zh", None)).is_none());
        let reason = skip_reason(&e, &dataset("smoke-en", None)).unwrap();
        assert!(reason.contains("allowlist"));
    }

    #[test]
    fn langs_allowlist_matches_exact_and_prefix() {
        let e = engine("e", None, Some(vec!["zh".into(), "en".into()]));
        assert!(skip_reason(&e, &dataset("d", Some("zh"))).is_none());
        assert!(skip_reason(&e, &dataset("d", Some("zh-Hans"))).is_none()); // prefix match
        assert!(skip_reason(&e, &dataset("d", Some("en-US"))).is_none());
        assert!(skip_reason(&e, &dataset("d", Some("ru"))).is_some());
        // reverse direction: engine lists zh-Hans, dataset says zh
        let e2 = engine("e2", None, Some(vec!["zh-Hans".into()]));
        assert!(skip_reason(&e2, &dataset("d", Some("zh"))).is_none());
    }

    #[test]
    fn fully_errored_detection() {
        let mk = |error: bool| UttResult {
            id: "u".into(),
            audio_seconds: None,
            error: if error { Some("boom".into()) } else { None },
            ref_text: String::new(),
            hyp_text: None,
            norm_ref: String::new(),
            norm_hyp: None,
            s: 0,
            d: 0,
            i: 0,
            n_ref: 0,
            error_rate_pct: 0.0,
            decode_seconds: None,
            rtf: None,
            stream: None,
        };
        let run = RunResult {
            engine: "e".into(),
            engine_type: "mock".into(),
            dataset: "d".into(),
            metric: "wer".into(),
            normalizer: "none".into(),
            normalize_numbers: false,
            lang: "en".into(),
            startup_ms: 0.0,
            peak_rss_mb: None,
            model_bytes: None,
            repeats: 1,
            wall_seconds: 0.0,
            error_utterances: 2,
            offline: None,
            stream: None,
            utterances: vec![mk(true), mk(true)],
        };
        let ok_run = RunResult {
            utterances: vec![mk(true), mk(false)],
            error_utterances: 1,
            ..run.clone()
        };
        let empty_run = RunResult {
            utterances: vec![],
            ..run.clone()
        };
        let results = BenchResults {
            tool: "voxbench".into(),
            tool_version: "0".into(),
            bench_name: "t".into(),
            generated_at: String::new(),
            environment: EnvInfo {
                os: "t".into(),
                arch: "x".into(),
                cpu: "c".into(),
                cores: 1,
            },
            config: BenchConfig {
                name: "t".into(),
                threads: 1,
                repeats: 1,
                modes: Modes::default(),
                engines: vec![],
                datasets: vec![],
            },
            runs: vec![run, ok_run, empty_run],
            skipped_pairs: vec![],
        };
        let bad = fully_errored_runs(&results);
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].dataset, "d");
    }

    #[test]
    fn end_to_end_filtering_with_mock() {
        // two engines, two datasets, allowlists select a diagonal
        let cfg = BenchConfig {
            name: "filter-test".into(),
            threads: 1,
            repeats: 1,
            modes: Modes {
                offline: true,
                streaming: false,
            },
            engines: vec![
                engine("e-zh", None, Some(vec!["zh".into()])),
                engine("e-en", Some(vec!["ds-en".into()]), None),
            ],
            datasets: vec![dataset("ds-zh", Some("zh")), dataset("ds-en", Some("en"))],
        };
        // point the manifests at the checked-in mock manifest
        let mut cfg = cfg;
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        for d in &mut cfg.datasets {
            d.manifest = dir
                .join("examples/mock/manifest.jsonl")
                .to_string_lossy()
                .to_string();
        }
        let results = run_bench(&cfg).unwrap();
        let keys: Vec<(String, String)> = results
            .runs
            .iter()
            .map(|r| (r.engine.clone(), r.dataset.clone()))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("e-zh".to_string(), "ds-zh".to_string()),
                ("e-en".to_string(), "ds-en".to_string())
            ]
        );
        assert_eq!(results.skipped_pairs.len(), 2);
        assert!(fully_errored_runs(&results).is_empty());
        // no zero-score trap: every executed pair produced scores
        for r in &results.runs {
            assert!(
                r.offline.is_some(),
                "{} x {} produced no offline scores",
                r.engine,
                r.dataset
            );
        }
    }
}
