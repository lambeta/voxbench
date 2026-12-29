//! Adapter for the TinyASR C bridge (`adapters/tinyasr-c`). Spawns one
//! bridge process per engine and drives it over TSV lines on stdin / JSON
//! lines on stdout. The Rust core never links TinyASR.

use std::io::{BufRead, BufReader};
use std::process::ChildStdout;
use std::time::Instant;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{sum_model_bytes, Adapter, ChildProc, EngineOutput, Mode, ModeOutput, UtteranceInput};
use crate::config::EngineConfig;
use crate::metrics::PushEvents;

pub struct TinyasrCAdapter {
    proc: ChildProc,
    reader: BufReader<ChildStdout>,
    startup_ms: f64,
    model_paths: Vec<String>,
}

#[derive(Deserialize)]
struct BridgeReady {
    ready: Option<bool>,
    load_ms: Option<f64>,
}

#[derive(Deserialize)]
struct BridgeModeResult {
    text: Option<String>,
    decode_seconds: Option<f64>,
    events: Option<Vec<PushEvents>>,
}

#[derive(Deserialize)]
struct BridgeResponse {
    error: Option<String>,
    offline: Option<BridgeModeResult>,
    stream: Option<BridgeModeResult>,
}

impl TinyasrCAdapter {
    pub fn spawn(cfg: &EngineConfig) -> Result<Self> {
        let bin = cfg
            .bridge_bin
            .clone()
            .context("tinyasr_c engine requires bridge_bin")?;
        let models = cfg
            .model_paths
            .clone()
            .context("tinyasr_c engine requires model_paths")?;
        let vad = cfg
            .vad_path
            .clone()
            .context("tinyasr_c engine requires vad_path")?;
        let mut args: Vec<String> = Vec::new();
        for m in &models {
            args.push("--model".into());
            args.push(m.clone());
        }
        args.push("--vad".into());
        args.push(vad);
        if let Some(para) = &cfg.para_path {
            args.push("--para".into());
            args.push(para.clone());
        }
        args.push("--threads".into());
        args.push(cfg.threads.unwrap_or(4).to_string());

        let t0 = Instant::now();
        let mut proc = ChildProc::spawn(&bin, &args, &[])?;
        let stdout = proc
            .child
            .stdout
            .take()
            .context("bridge stdout not captured")?;
        let mut reader = BufReader::new(stdout);

        let mut ready_line = String::new();
        reader
            .read_line(&mut ready_line)
            .context("bridge closed stdout before ready line")?;
        let ready: BridgeReady = serde_json::from_str(ready_line.trim())
            .with_context(|| format!("bad bridge ready line: {}", ready_line.trim()))?;
        anyhow::ensure!(ready.ready == Some(true), "bridge failed to become ready");
        let startup_ms = ready
            .load_ms
            .unwrap_or_else(|| t0.elapsed().as_secs_f64() * 1000.0);

        Ok(TinyasrCAdapter {
            proc,
            reader,
            startup_ms,
            model_paths: models,
        })
    }

    fn read_response(&mut self) -> Result<BridgeResponse> {
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .context("bridge closed stdout mid-run")?;
        serde_json::from_str(line.trim())
            .with_context(|| format!("bad bridge response: {}", line.trim()))
    }
}

impl Adapter for TinyasrCAdapter {
    fn startup_ms(&self) -> f64 {
        self.startup_ms
    }

    fn transcribe(&mut self, mode: Mode, utt: &UtteranceInput) -> Result<EngineOutput> {
        let wav = utt
            .audio_path
            .as_deref()
            .context("tinyasr_c requires an audio_path for every utterance")?;
        self.proc
            .write_line(&format!("{}\t{}\t{}", utt.lang, mode.as_str(), wav))?;
        let resp = self.read_response()?;
        if let Some(err) = resp.error {
            return Ok(EngineOutput {
                error: Some(err),
                ..Default::default()
            });
        }
        let mut out = EngineOutput::default();
        if let Some(o) = resp.offline {
            out.offline = Some(ModeOutput {
                text: o.text.unwrap_or_default(),
                decode_seconds: o.decode_seconds,
                events: None,
            });
        }
        if let Some(s) = resp.stream {
            out.stream = Some(ModeOutput {
                text: s.text.unwrap_or_default(),
                decode_seconds: s.decode_seconds,
                events: s.events,
            });
        }
        Ok(out)
    }

    fn child_pid(&self) -> Option<u32> {
        Some(self.proc.child.id())
    }

    fn model_bytes(&self) -> Option<u64> {
        sum_model_bytes(&self.model_paths)
    }
}
