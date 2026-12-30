//! Bench configuration: TOML schema, `${ENV}` expansion, path resolution
//! relative to the config file's parent directory.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

/// On-disk TOML layout: `[bench]` table plus `[[engines]]` and `[[datasets]]`.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct ConfigFile {
    pub bench: BenchSection,
    #[serde(default)]
    pub engines: Vec<EngineConfig>,
    #[serde(default)]
    pub datasets: Vec<DatasetConfig>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct BenchSection {
    pub name: String,
    #[serde(default = "default_threads")]
    pub threads: usize,
    #[serde(default = "default_repeats")]
    pub repeats: usize,
    #[serde(default = "default_true")]
    pub offline: bool,
    #[serde(default)]
    pub streaming: bool,
}

fn default_true() -> bool {
    true
}

impl ConfigFile {
    fn into_config(self) -> BenchConfig {
        BenchConfig {
            name: self.bench.name,
            threads: self.bench.threads,
            repeats: self.bench.repeats,
            modes: Modes {
                offline: self.bench.offline,
                streaming: self.bench.streaming,
            },
            engines: self.engines,
            datasets: self.datasets,
        }
    }
}

/// In-memory bench configuration with all paths resolved.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct BenchConfig {
    pub name: String,
    #[serde(default = "default_threads")]
    pub threads: usize,
    #[serde(default = "default_repeats")]
    pub repeats: usize,
    #[serde(default)]
    pub modes: Modes,
    #[serde(default)]
    pub engines: Vec<EngineConfig>,
    #[serde(default)]
    pub datasets: Vec<DatasetConfig>,
}

#[derive(Debug, Clone, Copy, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Modes {
    pub offline: bool,
    pub streaming: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            offline: true,
            streaming: false,
        }
    }
}

fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}
fn default_repeats() -> usize {
    1
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct EngineConfig {
    pub name: String,
    #[serde(rename = "type")]
    pub engine_type: String,
    /// Default recognition language; the dataset `lang` wins when set.
    pub lang: Option<String>,
    /// Cross-lingual test override: force this lang for every dataset.
    pub lang_override: Option<String>,
    /// Allowlist of dataset names to run. None (default) = all datasets.
    pub datasets: Option<Vec<String>>,
    /// Allowlist of language codes the engine supports (exact or
    /// prefix-before-`-` match, case-insensitive, against the dataset's
    /// effective lang). None (default) = all languages.
    pub langs: Option<Vec<String>>,

    // tinyasr_c
    pub bridge_bin: Option<String>,
    pub model_paths: Option<Vec<String>>,
    pub vad_path: Option<String>,
    pub para_path: Option<String>,
    pub threads: Option<u32>,

    // jsonl
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    pub timeout_seconds: Option<f64>,

    // mock
    pub error_rate: Option<f64>,
    pub wer_insertions: Option<f64>,
    pub seed: Option<u64>,
    pub streaming_drop_words: Option<f64>,
    pub fixed_decode_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct DatasetConfig {
    pub name: String,
    pub manifest: String,
    pub metric: Metric,
    #[serde(default = "default_normalizer")]
    pub normalizer: String,
    #[serde(default)]
    pub normalize_numbers: bool,
    pub lang: Option<String>,
}

fn default_normalizer() -> String {
    "none".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    Wer,
    Cer,
}

impl Metric {
    pub fn as_str(&self) -> &'static str {
        match self {
            Metric::Wer => "wer",
            Metric::Cer => "cer",
        }
    }
}

impl BenchConfig {
    /// Load a TOML config, expanding `${VAR}` references in the raw text and
    /// resolving relative paths against the config file's parent directory.
    pub fn load(path: &Path) -> Result<LoadedConfig> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config {}", path.display()))?;
        let expanded = expand_env_vars(&raw)?;
        let dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let mut file_cfg: ConfigFile = toml::from_str(&expanded)
            .with_context(|| format!("invalid TOML in {}", path.display()))?;
        file_cfg.resolve_paths(&dir);
        Ok(LoadedConfig {
            config: file_cfg.into_config(),
        })
    }
}

impl ConfigFile {
    fn resolve_paths(&mut self, base: &Path) {
        for e in &mut self.engines {
            if let Some(b) = &mut e.bridge_bin {
                *b = resolve_path(base, b);
            }
            if let Some(paths) = &mut e.model_paths {
                for p in paths.iter_mut() {
                    *p = resolve_path(base, p);
                }
            }
            if let Some(p) = &mut e.vad_path {
                *p = resolve_path(base, p);
            }
            if let Some(p) = &mut e.para_path {
                *p = resolve_path(base, p);
            }
        }
        for d in &mut self.datasets {
            d.manifest = resolve_path(base, &d.manifest);
        }
    }
}

pub struct LoadedConfig {
    pub config: BenchConfig,
}

/// `${VAR}` expansion for string values. Unknown variables are an error so a
/// misconfigured run fails loudly instead of silently using a literal path.
pub fn expand_env_vars(text: &str) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            let end = text[i + 2..]
                .find('}')
                .map(|j| i + 2 + j)
                .context("unterminated ${VAR} reference in config")?;
            let name = &text[i + 2..end];
            anyhow::ensure!(!name.is_empty(), "empty ${{}} variable name in config");
            let val = std::env::var(name).with_context(|| {
                format!("environment variable ${{{name}}} is not set (required by config)")
            })?;
            out.push_str(&val);
            i = end + 1;
        } else {
            // push one UTF-8 char
            let ch_len = utf8_len(bytes[i]);
            out.push_str(&text[i..i + ch_len]);
            i += ch_len;
        }
    }
    Ok(out)
}

fn utf8_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

fn resolve_path(base: &Path, p: &str) -> String {
    let pb = PathBuf::from(p);
    if pb.is_absolute() {
        p.to_string()
    } else {
        base.join(pb).to_string_lossy().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_expansion_basic() {
        std::env::set_var("VOXBENCH_TEST_DIR", "/tmp/voxbench-test-models");
        let out = expand_env_vars("model = \"${VOXBENCH_TEST_DIR}/zh.tzf\"").unwrap();
        assert_eq!(out, "model = \"/tmp/voxbench-test-models/zh.tzf\"");
    }

    #[test]
    fn env_expansion_unknown_var_errors() {
        assert!(expand_env_vars("x = \"${VOXBENCH_DEFINITELY_MISSING_VAR}\"").is_err());
    }

    #[test]
    fn env_expansion_leaves_dollar_alone() {
        let out = expand_env_vars("cost = \"$5\"").unwrap();
        assert_eq!(out, "cost = \"$5\"");
    }

    #[test]
    fn relative_paths_resolve_against_config_dir() {
        let dir = std::env::temp_dir().join("voxbench-cfg-test");
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("b.toml");
        std::fs::write(
            &cfg_path,
            r#"
[bench]
name = "t"

[[engines]]
name = "m"
type = "mock"
bridge_bin = "bin/bridge"

[[datasets]]
name = "d"
manifest = "data/m.jsonl"
metric = "wer"
"#,
        )
        .unwrap();
        let loaded = BenchConfig::load(&cfg_path).unwrap();
        assert!(loaded.config.engines[0]
            .bridge_bin
            .as_ref()
            .unwrap()
            .ends_with("bin/bridge"));
        assert!(loaded.config.datasets[0].manifest.ends_with("data/m.jsonl"));
        // absolute paths stay untouched
        assert!(Path::new(loaded.config.engines[0].bridge_bin.as_ref().unwrap()).is_absolute());
    }
}
