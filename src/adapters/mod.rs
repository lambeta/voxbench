//! Engine adapters. Every real ASR engine runs in a child process; the Rust
//! core never links engine code. Only the deterministic `mock` engine lives
//! inside the core (for tests and CI).

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};

use anyhow::{Context, Result};

use crate::config::EngineConfig;
use crate::metrics::PushEvents;

pub mod jsonl;
pub mod mock;
pub mod tinyasr_c;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Offline,
    Stream,
    Both,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Offline => "offline",
            Mode::Stream => "stream",
            Mode::Both => "both",
        }
    }
}

/// One utterance handed to an adapter.
#[derive(Debug, Clone)]
pub struct UtteranceInput {
    pub id: String,
    /// absolute path; None only for mock entries with explicit audio_seconds
    pub audio_path: Option<String>,
    /// audio duration in seconds (manifest value or WAV header)
    pub audio_seconds: Option<f64>,
    pub lang: String,
    /// ground truth text (mock engine derives its output from it)
    pub reference: String,
}

/// Adapter response for one utterance (one or both modes).
#[derive(Debug, Clone, Default)]
pub struct EngineOutput {
    pub offline: Option<ModeOutput>,
    pub stream: Option<ModeOutput>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ModeOutput {
    pub text: String,
    pub decode_seconds: Option<f64>,
    /// cumulative push events with t_audio (streaming only)
    pub events: Option<Vec<PushEvents>>,
}

pub trait Adapter {
    /// wall ms from process spawn to engine-ready
    fn startup_ms(&self) -> f64;
    /// run one utterance in the given mode(s)
    fn transcribe(&mut self, mode: Mode, utt: &UtteranceInput) -> Result<EngineOutput>;
    /// child process id for RSS sampling, if any
    fn child_pid(&self) -> Option<u32>;
    /// model file bytes summed from config (used for the model-size metric)
    fn model_bytes(&self) -> Option<u64>;
}

/// Build the adapter for an engine config.
pub fn build_adapter(cfg: &EngineConfig) -> Result<Box<dyn Adapter>> {
    match cfg.engine_type.as_str() {
        "mock" => Ok(Box::new(mock::MockAdapter::new(cfg))),
        "tinyasr_c" => Ok(Box::new(tinyasr_c::TinyasrCAdapter::spawn(cfg)?)),
        "jsonl" => Ok(Box::new(jsonl::JsonlAdapter::spawn(cfg)?)),
        other => anyhow::bail!("unknown engine type {other:?} for engine {:?}", cfg.name),
    }
}

/// Sample a child process RSS in MB on Unix (`ps -o rss= -p <pid>`, KiB).
/// Returns None on unsupported platforms / dead processes.
pub fn sample_rss_mb(pid: u32) -> Option<f64> {
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let kb: f64 = text.trim().parse().ok()?;
    Some(kb / 1024.0)
}

/// Sum of file sizes for the configured model paths.
pub fn sum_model_bytes(paths: &[String]) -> Option<u64> {
    let mut total = 0u64;
    for p in paths {
        total += std::fs::metadata(p).ok()?.len();
    }
    Some(total)
}

/// Owns a spawned child plus its stdin, with cleanup on drop.
pub struct ChildProc {
    pub child: Child,
    pub stdin: ChildStdin,
}

impl ChildProc {
    pub fn spawn(command: &str, args: &[String], env: &[(String, String)]) -> Result<Self> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("cannot spawn {command}"))?;
        let stdin = child.stdin.take().context("child stdin not captured")?;
        Ok(ChildProc { child, stdin })
    }

    pub fn write_line(&mut self, line: &str) -> Result<()> {
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;
        Ok(())
    }
}

impl Drop for ChildProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
