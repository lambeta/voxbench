//! Generic line-delimited-JSON subprocess adapter: speaks to any external
//! ASR engine (Python, C++, Go, ...) that follows the protocol in
//! `docs/PROTOCOL.md`:
//!   1. core sends `{"cmd":"init","config":{...}}` — adapter replies
//!      `{"ready":true}` (optionally with `load_ms`);
//!   2. core sends one JSON line per utterance
//!      `{"audio_path","lang","mode","context"}` — adapter replies with a
//!      JSON object containing `text` or `error`.
//!
//! The child is spawned once per (engine, dataset, run). Non-JSON stdout
//! lines are counted as warnings (adapters must log to stderr). Responses
//! have a per-utterance timeout (`timeout_seconds`, default 300).

use std::io::{BufRead, BufReader};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{Adapter, ChildProc, EngineOutput, Mode, ModeOutput, UtteranceInput};
use crate::config::EngineConfig;
use crate::metrics::PushEvents;

pub struct JsonlAdapter {
    proc: ChildProc,
    lines: mpsc::Receiver<String>,
    startup_ms: f64,
    timeout: Duration,
    non_json_warnings: usize,
}

#[derive(Debug, Deserialize)]
struct JsonlResponse {
    ready: Option<bool>,
    load_ms: Option<f64>,
    text: Option<String>,
    error: Option<String>,
    decode_seconds: Option<f64>,
    events: Option<Vec<PushEvents>>,
}

impl JsonlAdapter {
    pub fn spawn(cfg: &EngineConfig) -> Result<Self> {
        let command = cfg
            .command
            .clone()
            .context("jsonl engine requires command")?;
        anyhow::ensure!(!command.is_empty(), "jsonl engine command is empty");
        let timeout = Duration::from_secs_f64(cfg.timeout_seconds.unwrap_or(300.0).max(1.0));

        let t0 = Instant::now();
        let mut proc = ChildProc::spawn(&command[0], &command[1..], &cfg.env)?;
        let stdout = proc
            .child
            .stdout
            .take()
            .context("child stdout not captured")?;
        let (tx, rx) = mpsc::channel::<String>();

        // background reader thread: one stdout line per message, so every
        // read (handshake included) can use recv_timeout
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let mut adapter = JsonlAdapter {
            proc,
            lines: rx,
            startup_ms: 0.0,
            timeout,
            non_json_warnings: 0,
        };

        // init handshake
        let init = serde_json::json!({"cmd": "init", "config": engine_init_config(cfg)});
        adapter.proc.write_line(&init.to_string())?;
        let resp = adapter.recv_json("init handshake")?;
        anyhow::ensure!(
            resp.ready == Some(true),
            "jsonl adapter init failed: {resp:?}"
        );
        adapter.startup_ms = resp
            .load_ms
            .unwrap_or_else(|| t0.elapsed().as_secs_f64() * 1000.0);

        Ok(adapter)
    }

    /// Receive lines until a JSON object arrives; non-JSON stdout lines are
    /// skipped with a warning (adapters must log human output to stderr).
    fn recv_json(&mut self, what: &str) -> Result<JsonlResponse> {
        for _ in 0..1000 {
            let line = match self.lines.recv_timeout(self.timeout) {
                Ok(l) => l,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    anyhow::bail!(
                        "{what}: jsonl adapter timed out after {} s",
                        self.timeout.as_secs()
                    )
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    anyhow::bail!("{what}: jsonl adapter exited without answering")
                }
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<JsonlResponse>(trimmed) {
                Ok(r) => return Ok(r),
                Err(_) => {
                    self.non_json_warnings += 1;
                    eprintln!(
                        "warning: jsonl adapter printed a non-JSON stdout line ({}); adapters must log to stderr: {}",
                        self.non_json_warnings, trimmed
                    );
                }
            }
        }
        anyhow::bail!("{what}: jsonl adapter kept printing non-JSON output")
    }

    fn transcribe_one(&mut self, mode: Mode, utt: &UtteranceInput) -> Result<ModeOutput> {
        let req = serde_json::json!({
            "audio_path": utt.audio_path,
            "lang": utt.lang,
            "mode": mode.as_str(),
            "context": null,
        });
        self.proc.write_line(&req.to_string())?;
        let resp = self.recv_json(&format!("utterance {}", utt.id))?;
        if let Some(err) = resp.error {
            anyhow::bail!("adapter error for {}: {err}", utt.id);
        }
        Ok(ModeOutput {
            text: resp.text.unwrap_or_default(),
            decode_seconds: resp.decode_seconds,
            events: resp.events,
        })
    }
}

/// Everything in an engine config that is not core bookkeeping is forwarded
/// to the adapter as its init config (model choices, device, etc.).
fn engine_init_config(cfg: &EngineConfig) -> serde_json::Value {
    let mut v = serde_json::to_value(cfg).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = v.as_object_mut() {
        for key in ["name", "type", "command", "env", "timeout_seconds"] {
            obj.remove(key);
        }
    }
    v
}

impl Adapter for JsonlAdapter {
    fn startup_ms(&self) -> f64 {
        self.startup_ms
    }

    fn transcribe(&mut self, mode: Mode, utt: &UtteranceInput) -> Result<EngineOutput> {
        let mut out = EngineOutput::default();
        match mode {
            Mode::Offline => out.offline = Some(self.transcribe_one(Mode::Offline, utt)?),
            Mode::Stream => out.stream = Some(self.transcribe_one(Mode::Stream, utt)?),
            Mode::Both => {
                // generic adapters cannot reuse decoder state across modes;
                // run the two passes as separate requests
                out.offline = Some(self.transcribe_one(Mode::Offline, utt)?);
                out.stream = Some(self.transcribe_one(Mode::Stream, utt)?);
            }
        }
        Ok(out)
    }

    fn child_pid(&self) -> Option<u32> {
        Some(self.proc.child.id())
    }

    fn model_bytes(&self) -> Option<u64> {
        None
    }
}
