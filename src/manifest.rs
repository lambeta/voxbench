//! Dataset manifest: JSONL with one utterance per line.
//! `audio_path` is resolved relative to the manifest file's directory.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct ManifestEntry {
    /// optional: mock datasets may omit it when `audio_seconds` is given
    pub audio_path: Option<String>,
    pub text: String,
    pub lang: Option<String>,
    pub id: Option<String>,
    pub audio_seconds: Option<f64>,
}

impl ManifestEntry {
    pub fn resolved_audio_path(&self, manifest_dir: &Path) -> Option<PathBuf> {
        self.audio_path.as_ref().map(|p| {
            let pb = PathBuf::from(p);
            if pb.is_absolute() {
                pb
            } else {
                manifest_dir.join(pb)
            }
        })
    }
}

pub fn load_manifest(path: &Path) -> Result<Vec<ManifestEntry>> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read manifest {}", path.display()))?;
    let mut out = Vec::new();
    for (lineno, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let entry: ManifestEntry = serde_json::from_str(line)
            .with_context(|| format!("bad manifest line {} in {}", lineno + 1, path.display()))?;
        out.push(entry);
    }
    anyhow::ensure!(
        !out.is_empty(),
        "manifest {} has no utterances",
        path.display()
    );
    Ok(out)
}
