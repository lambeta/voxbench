//! voxbenc — cross-platform ASR evaluation workbench.
//!
//! Subcommands:
//!   voxbenc run --config <path> [--out <dir>]
//!   voxbenc compare <baseline.json> <candidate.json> [--max-wer-delta <pp>]

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use voxbenc::{compare, config, report, runner};

#[derive(Parser)]
#[command(
    name = "voxbenc",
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
                "voxbenc: running bench {:?} ({} engines x {} datasets)",
                cfg.name,
                cfg.engines.len(),
                cfg.datasets.len()
            );
            let results = runner::run_bench(&cfg)?;
            report::write_outputs(&results, &out_dir)?;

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
            Ok(ExitCode::SUCCESS)
        }
        Commands::Compare {
            baseline,
            candidate,
            max_wer_delta,
        } => compare::run_compare(&baseline, &candidate, max_wer_delta).context("compare failed"),
    }
}
