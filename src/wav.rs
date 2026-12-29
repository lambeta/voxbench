//! Minimal RIFF/WAVE reader: duration + format info for manifest entries.
//! Walks chunks instead of assuming a 44-byte header (macOS `afconvert` WAVs
//! carry extra chunks).

use std::path::Path;

use anyhow::{Context, Result};

#[derive(Debug, Clone, Copy)]
pub struct WavInfo {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    /// Data chunk size declared by the header, clamped to the bytes actually
    /// present in the file (never trust the header size blindly).
    pub data_bytes: u64,
}

impl WavInfo {
    /// Duration in seconds for PCM data.
    pub fn duration_seconds(&self) -> f64 {
        let bytes_per_sample = (self.bits_per_sample / 8).max(1) as u64;
        let byte_rate = self.sample_rate as u64 * bytes_per_sample * self.channels.max(1) as u64;
        if byte_rate == 0 {
            0.0
        } else {
            self.data_bytes as f64 / byte_rate as f64
        }
    }
}

/// Parse a RIFF/WAVE file and return format info.
pub fn read_wav_info(path: &Path) -> Result<WavInfo> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    parse_wav_info(&bytes).with_context(|| format!("bad WAV file {}", path.display()))
}

pub fn parse_wav_info(bytes: &[u8]) -> Result<WavInfo> {
    anyhow::ensure!(bytes.len() >= 12, "file too short for RIFF header");
    anyhow::ensure!(&bytes[0..4] == b"RIFF", "not a RIFF file");
    anyhow::ensure!(&bytes[8..12] == b"WAVE", "not a WAVE file");
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u32, u16)> = None; // channels, rate, bits
    let mut data_bytes: Option<u64> = None;
    let mut first_data_pos = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let sz = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as u64;
        let body = pos + 8;
        if id == b"fmt " && body + 16 <= bytes.len() {
            let channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            let rate = u32::from_le_bytes([
                bytes[body + 4],
                bytes[body + 5],
                bytes[body + 6],
                bytes[body + 7],
            ]);
            let bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            fmt = Some((channels, rate, bits));
        } else if id == b"data" && first_data_pos.is_none() {
            // clamp to bytes actually present (chunk sizes may be wrong / file truncated)
            let avail = (bytes.len() - body) as u64;
            data_bytes = Some(sz.min(avail));
            first_data_pos = Some(body);
        }
        // advance to next chunk (chunks are word-aligned)
        let advance = sz + (sz & 1);
        pos = body
            .checked_add(advance as usize)
            .filter(|&p| p <= bytes.len())
            .unwrap_or(bytes.len());
        if fmt.is_some() && data_bytes.is_some() {
            break;
        }
    }
    let (channels, rate, bits) = fmt.context("missing fmt chunk")?;
    let data_bytes = data_bytes.context("missing data chunk")?;
    Ok(WavInfo {
        channels,
        sample_rate: rate,
        bits_per_sample: bits,
        data_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_wav(extra_chunk: bool) -> Vec<u8> {
        let samples: Vec<i16> = vec![0; 16000 * 3]; // 3 seconds of 16 kHz mono s16
        let data_len = (samples.len() * 2) as u32;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        let mut riff_size = 4u32;
        let mut fmt = Vec::new();
        fmt.extend_from_slice(b"fmt ");
        fmt.extend_from_slice(&16u32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes()); // PCM
        fmt.extend_from_slice(&1u16.to_le_bytes()); // mono
        fmt.extend_from_slice(&16000u32.to_le_bytes());
        fmt.extend_from_slice(&(16000u32 * 2).to_le_bytes()); // byte rate
        fmt.extend_from_slice(&2u16.to_le_bytes()); // block align
        fmt.extend_from_slice(&16u16.to_le_bytes());
        let mut extra = Vec::new();
        if extra_chunk {
            extra.extend_from_slice(b"LIST");
            extra.extend_from_slice(&20u32.to_le_bytes());
            extra.extend_from_slice(b"INFOsome info here!!"); // exactly 20 bytes
        }
        riff_size += (fmt.len() + extra.len() + 8 + data_len as usize) as u32;
        v.extend_from_slice(&riff_size.to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(&fmt);
        v.extend_from_slice(&extra);
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    }

    #[test]
    fn parses_plain_44_byte_header() {
        let info = parse_wav_info(&make_wav(false)).unwrap();
        assert_eq!(info.channels, 1);
        assert_eq!(info.sample_rate, 16000);
        assert!((info.duration_seconds() - 3.0).abs() < 1e-6);
    }

    #[test]
    fn parses_wav_with_extra_chunk() {
        let info = parse_wav_info(&make_wav(true)).unwrap();
        assert!((info.duration_seconds() - 3.0).abs() < 1e-6);
    }

    #[test]
    fn clamps_data_size_to_actual_bytes() {
        let mut wav = make_wav(false);
        // corrupt the data chunk size to something huge
        let idx = wav.windows(4).position(|w| w == b"data").unwrap();
        wav[idx + 4..idx + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        let info = parse_wav_info(&wav).unwrap();
        assert!(info.duration_seconds() < 10.0);
    }
}
