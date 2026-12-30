//! `voxbench compare` — CI regression gate between two `results.json` files.
//! Compares the per (engine, dataset) offline micro error rate in percentage
//! points: exits 1 (with a printed table) if any candidate value increased by
//! more than the threshold or a baseline key is missing from the candidate;
//! exits 0 and prints OK when everything passes.

use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result};

use crate::runner::BenchResults;

#[derive(Debug, Clone)]
pub struct Comparison {
    pub rows: Vec<Row>,
    pub ok: bool,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub engine: String,
    pub dataset: String,
    pub baseline_pct: f64,
    pub candidate_pct: Option<f64>,
    pub delta_pp: Option<f64>,
    pub failed: bool,
    pub reason: String,
}

pub fn compare_results(
    baseline: &BenchResults,
    candidate: &BenchResults,
    max_wer_delta_pp: f64,
) -> Comparison {
    let mut rows = Vec::new();
    let mut ok = true;
    for base in &baseline.runs {
        let key = format!("{}/{}", base.engine, base.dataset);
        let Some(b_off) = base.offline.as_ref() else {
            continue;
        };
        let cand = candidate
            .runs
            .iter()
            .find(|c| c.engine == base.engine && c.dataset == base.dataset);
        let (cand_pct, delta, failed, reason) = match cand.and_then(|c| c.offline.as_ref()) {
            None => {
                ok = false;
                (None, None, true, "missing in candidate".to_string())
            }
            Some(c_off) => {
                let delta = c_off.micro_error_pct - b_off.micro_error_pct;
                if delta > max_wer_delta_pp {
                    ok = false;
                    (
                        Some(c_off.micro_error_pct),
                        Some(delta),
                        true,
                        format!("+{delta:.2} pp exceeds +{max_wer_delta_pp:.2} pp"),
                    )
                } else {
                    (
                        Some(c_off.micro_error_pct),
                        Some(delta),
                        false,
                        "ok".to_string(),
                    )
                }
            }
        };
        rows.push(Row {
            engine: base.engine.clone(),
            dataset: base.dataset.clone(),
            baseline_pct: b_off.micro_error_pct,
            candidate_pct: cand_pct,
            delta_pp: delta,
            failed,
            reason: format!("{reason} [{key}]"),
        });
    }
    Comparison { rows, ok }
}

pub fn print_comparison(comp: &Comparison) {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<28} {:<24} {:>10} {:>10} {:>10}  {:<6} {}",
        "engine", "dataset", "base %", "cand %", "Δ pp", "status", "reason"
    );
    for r in &comp.rows {
        let _ = writeln!(
            out,
            "{:<28} {:<24} {:>10.2} {:>10} {:>10}  {:<6} {}",
            r.engine,
            r.dataset,
            r.baseline_pct,
            r.candidate_pct
                .map(|v| format!("{v:.2}"))
                .unwrap_or_else(|| "—".into()),
            r.delta_pp
                .map(|v| format!("{v:+.2}"))
                .unwrap_or_else(|| "—".into()),
            if r.failed { "FAIL" } else { "ok" },
            r.reason
        );
    }
    if comp.ok {
        let _ = writeln!(
            out,
            "OK: all (engine, dataset) error rates within threshold"
        );
    } else {
        let _ = writeln!(out, "REGRESSION: one or more (engine, dataset) pairs exceeded the threshold or went missing");
    }
    print!("{out}");
}

pub fn load_results(path: &Path) -> Result<BenchResults> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read results file {}", path.display()))?;
    let parsed: BenchResults = serde_json::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("bad results file {}: {e}", path.display()))?;
    Ok(parsed)
}

pub fn run_compare(
    baseline_path: &Path,
    candidate_path: &Path,
    max_delta_pp: f64,
) -> Result<ExitCode> {
    let baseline = load_results(baseline_path)?;
    let candidate = load_results(candidate_path)?;
    let comp = compare_results(&baseline, &candidate, max_delta_pp);
    print_comparison(&comp);
    Ok(if comp.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BenchConfig, Modes};
    use crate::runner::{BenchResults, EnvInfo, ModeAgg, RunResult};

    fn results_with(engine: &str, dataset: &str, micro_pct: f64) -> BenchResults {
        BenchResults {
            tool: "voxbench".to_string(),
            tool_version: "0".to_string(),
            bench_name: "t".into(),
            generated_at: "2026-01-01T00:00:00Z".into(),
            environment: EnvInfo {
                os: "test".into(),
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
            runs: vec![RunResult {
                engine: engine.into(),
                engine_type: "mock".into(),
                dataset: dataset.into(),
                metric: "wer".into(),
                normalizer: "basic_en".into(),
                normalize_numbers: false,
                lang: "en".into(),
                startup_ms: 0.0,
                peak_rss_mb: None,
                model_bytes: None,
                repeats: 1,
                wall_seconds: 0.0,
                offline: Some(ModeAgg {
                    micro_error_pct: micro_pct,
                    ..Default::default()
                }),
                stream: None,
                utterances: vec![],
                error_utterances: 0,
            }],
            skipped_pairs: vec![],
        }
    }

    #[test]
    fn identical_passes() {
        let a = results_with("e", "d", 5.0);
        let comp = compare_results(&a, &a, 0.5);
        assert!(comp.ok);
    }

    #[test]
    fn small_improvement_passes() {
        let base = results_with("e", "d", 5.0);
        let cand = results_with("e", "d", 5.4);
        assert!(compare_results(&base, &cand, 0.5).ok);
    }

    #[test]
    fn regression_above_threshold_fails() {
        let base = results_with("e", "d", 5.0);
        let cand = results_with("e", "d", 5.6);
        let comp = compare_results(&base, &cand, 0.5);
        assert!(!comp.ok);
        assert!(comp.rows[0].failed);
    }

    #[test]
    fn exactly_at_threshold_passes() {
        let base = results_with("e", "d", 5.0);
        let cand = results_with("e", "d", 5.5);
        assert!(compare_results(&base, &cand, 0.5).ok);
    }

    #[test]
    fn missing_key_fails() {
        let base = results_with("e", "d", 5.0);
        let cand = results_with("e", "other-dataset", 1.0);
        let comp = compare_results(&base, &cand, 100.0);
        assert!(!comp.ok);
        assert_eq!(comp.rows[0].reason.contains("missing"), true);
    }

    #[test]
    fn improvement_never_fails() {
        let base = results_with("e", "d", 5.0);
        let cand = results_with("e", "d", 0.0);
        assert!(compare_results(&base, &cand, 0.5).ok);
    }
}
