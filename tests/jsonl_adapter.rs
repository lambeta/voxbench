//! Integration test for the generic `jsonl` subprocess adapter, using a tiny
//! stdlib-only Python fixture (`tests/fixtures/fake_jsonl_adapter.py`).
//! Skips gracefully when `python3` is unavailable (e.g. minimal CI runners).

use std::path::PathBuf;
use std::process::Command;

use voxbench::adapters::{Mode, UtteranceInput};
use voxbench::config::EngineConfig;

fn python3_available() -> bool {
    Command::new("python3")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_jsonl_adapter.py")
}

fn engine_config(extra: impl FnOnce(&mut EngineConfig)) -> EngineConfig {
    let mut cfg = EngineConfig {
        name: "fake".into(),
        engine_type: "jsonl".into(),
        lang: Some("en".into()),
        lang_override: None,
        datasets: None,
        langs: None,
        bridge_bin: None,
        model_paths: None,
        vad_path: None,
        para_path: None,
        threads: None,
        command: Some(vec![
            "python3".into(),
            fixture().to_string_lossy().to_string(),
        ]),
        env: Vec::new(),
        timeout_seconds: None,
        error_rate: None,
        wer_insertions: None,
        seed: None,
        streaming_drop_words: None,
        fixed_decode_ms: None,
    };
    extra(&mut cfg);
    cfg
}

fn utt(id: &str, audio: &str) -> UtteranceInput {
    UtteranceInput {
        id: id.into(),
        audio_path: Some(audio.into()),
        audio_seconds: Some(1.0),
        lang: "en".into(),
        reference: "ground truth".into(),
    }
}

#[test]
fn jsonl_adapter_roundtrip_offline_and_stream() {
    if !python3_available() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let mut adapter = voxbench::adapters::build_adapter(&engine_config(|_| {})).unwrap();
    assert!(adapter.startup_ms() >= 0.0);

    let out = adapter
        .transcribe(Mode::Both, &utt("u1", "/tmp/x.wav"))
        .unwrap();
    assert_eq!(out.offline.unwrap().text, "fake-en-offline");
    let s = out.stream.unwrap();
    assert_eq!(s.text, "fake-en-stream");
    assert!(s.events.as_ref().unwrap().len() == 2);
}

#[test]
fn jsonl_adapter_skips_non_json_stdout() {
    if !python3_available() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let mut adapter = voxbench::adapters::build_adapter(&engine_config(|_| {})).unwrap();
    let out = adapter
        .transcribe(Mode::Offline, &utt("u2", "/tmp/warn-me.wav"))
        .unwrap();
    assert_eq!(out.offline.unwrap().text, "fake-en-offline");
}

#[test]
fn jsonl_adapter_times_out() {
    if !python3_available() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let mut adapter =
        voxbench::adapters::build_adapter(&engine_config(|c| c.timeout_seconds = Some(1.0)))
            .unwrap();
    let err = adapter
        .transcribe(Mode::Offline, &utt("u3", "/tmp/slow.wav"))
        .unwrap_err();
    assert!(
        err.to_string().contains("timed out"),
        "unexpected error: {err:#}"
    );
}

#[test]
fn jsonl_adapter_reports_adapter_error_and_exit() {
    if !python3_available() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let mut adapter = voxbench::adapters::build_adapter(&engine_config(|_| {})).unwrap();
    // explicit error payload -> request fails cleanly
    let err = adapter
        .transcribe(Mode::Offline, &utt("u4", "/tmp/adapterror.wav"))
        .unwrap_err();
    assert!(
        err.to_string().contains("synthetic adapter failure"),
        "unexpected: {err:#}"
    );
    // process exit without answering -> disconnected error
    let err = adapter
        .transcribe(Mode::Offline, &utt("u5", "/tmp/crash.wav"))
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("exited") || msg.contains("timed out"),
        "unexpected: {msg}"
    );
}
