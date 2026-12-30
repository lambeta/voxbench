//! voxbench — cross-platform ASR evaluation workbench.
//!
//! Subcommands:
//!   voxbench run --config <path> [--out <dir>]
//!   voxbench compare <baseline.json> <candidate.json> [--max-wer-delta <pp>]

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use voxbench::{compare, config, report, runner};

#[derive(Parser)]
#[command(
    name = "voxbench",
    version,
    about = "Cross-platform ASR evaluation workbench"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run a benchmark defined by a TOML config
    Run {
        /// Path to the TOML config
        #[arg(long)]
        config: PathBuf,
        /// Output directory (default: runs/<bench-name>)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Regression gate: compare two results.json files
    Compare {
        baseline: PathBuf,
        candidate: PathBuf,
        /// Maximum allowed increase of the offline micro error rate, in
        /// percentage points, before exiting non-zero
        #[arg(long, default_value_t = 0.5)]
        max_wer_delta: f64,
    },
}

fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Run {
            config: cfg_path,
            out,
        } => {
            let loaded = config::BenchConfig::load(&cfg_path)?;
            let cfg = loaded.config;
            let out_dir = out.unwrap_or_else(|| PathBuf::from("runs").join(&cfg.name));
            println!(
                "voxbench: running bench {:?} ({} engines x {} datasets)",
                cfg.name,
                cfg.engines.len(),
                cfg.datasets.len()
            );
            let results = runner::run_bench(&cfg)?;
            report::write_outputs(&results, &out_dir)?;

            // exit code: a scheduled pair whose every utterance errored is a
            // failed run, even though the harness itself worked
            let failed_runs = runner::fully_errored_runs(&results);
            for run in &results.runs {
                if run.error_utterances > 0 {
                    eprintln!(
                        "warning: {} x {}: {}/{} utterances errored",
                        run.engine,
                        run.dataset,
                        run.error_utterances,
                        run.utterances.len()
                    );
                }
            }
            if !failed_runs.is_empty() {
                eprintln!("\nERROR: {} engine x dataset pair(s) produced no scores (every utterance errored):",
                    failed_runs.len());
                for r in &failed_runs {
                    eprintln!(
                        "  - {} x {} ({} utterance errors)",
                        r.engine, r.dataset, r.error_utterances
                    );
                }
            }
            if !results.skipped_pairs.is_empty() {
                println!(
                    "note: {} engine x dataset pair(s) skipped by config allowlists:",
                    results.skipped_pairs.len()
                );
                for s in &results.skipped_pairs {
                    println!("  - {} x {}: {}", s.engine, s.dataset, s.reason);
                }
            }

            println!(
                "\n{:<22} {:<20} {:>9} {:>9} {:>8} {:>9}",
                "engine", "dataset", "micro%", "macro%", "rtf", "x-realtime"
            );
            for run in &results.runs {
                if let Some(o) = &run.offline {
                    println!(
                        "{:<22} {:<20} {:>9.2} {:>9.2} {:>8.3} {:>8.1}x",
                        run.engine,
                        run.dataset,
                        o.micro_error_pct,
                        o.macro_error_pct,
                        o.rtf_mean,
                        o.x_realtime_mean
                    );
                }
                if let Some(s) = &run.stream {
                    println!(
                        "{:<22} {:<20} {:>9.2} {:>9} {:>8.3} {:>9}",
                        format!("{} (stream)", run.engine),
                        run.dataset,
                        s.micro_error_pct,
                        "S/O div:",
                        s.rtf_mean,
                        format!("{:.2}%", s.vs_offline_micro_error_pct)
                    );
                }
            }
            println!(
                "\nreport:  {}\nresults: {}\nsummary: {}",
                out_dir.join("report.html").display(),
                out_dir.join("results.json").display(),
                out_dir.join("summary.csv").display()
            );
            Ok(if failed_runs.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Commands::Compare {
            baseline,
            candidate,
            max_wer_delta,
        } => compare::run_compare(&baseline, &candidate, max_wer_delta).context("compare failed"),
    }
}
