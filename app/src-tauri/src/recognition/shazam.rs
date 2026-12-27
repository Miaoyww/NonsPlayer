//! Shazam 兼容音频指纹（星座图算法）与发现接口。
//!
//! 算法移植自 RustMusic（Apache-2.0），见 `RUSTMUSIC-LICENSE.txt`。
//! 流程：2048 点汉宁窗 FFT（步长 128）→ 频域/时域局部极大值扩散 →
//! 4 频段星座峰提取与抛物线插值 → 48 字节头 + IEEE CRC32 + TLV 编码 →
//! 请求 Shazam 匿名发现接口返回曲名、歌手、专辑与封面。

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;

use super::dsp::{crc32_ieee, fft_in_place};
use super::types::RecognizedMetadata;

pub(crate) const TARGET_SAMPLE_RATE: u32 = 16_000;
const FFT_SIZE: usize = 2048;
const HOP_SIZE: usize = 128;
const RING_CAP: usize = 256;
const HALF_FFT: usize = FFT_SIZE / 2 + 1;

#[derive(Clone, Copy, Debug)]
struct FrequencyPeak {
    fft_pass_number: u32,
    peak_magnitude: u16,
    corrected_peak_freq_bin: u16,
}

fn hanning_window() -> Vec<f64> {
    let m = FFT_SIZE + 2;
    (1..=FFT_SIZE)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * (i as f64) / ((m - 1) as f64)).cos()))
        .collect()
}

/// 自动增益归一化，避免低音量回采漏检真实音乐峰值。
fn normalize_pcm_16k(samples: &[i16]) -> Vec<i16> {
    let peak = samples.iter().map(|&s| (s as i32).abs()).max().unwrap_or(0);
    if !(120..12_000).contains(&peak) {
        return samples.to_vec();
    }
    let gain = (24_000.0 / (peak as f64)).min(24.0);
    samples
        .iter()
        .map(|&s| ((s as f64) * gain).clamp(-32767.0, 32767.0).round() as i16)
        .collect()
}

/// 生成 Shazam `.sig` Data URI；返回（URI、采样毫秒、峰值数量）。
pub(crate) fn build_signature_uri(samples_16k: &[i16]) -> Result<(String, u64, usize), String> {
    if samples_16k.len() < TARGET_SAMPLE_RATE as usize {
        return Err("采集到的音频过短".into());
    }
    let max_samples = (TARGET_SAMPLE_RATE as usize) * 12;
    let raw_slice = if samples_16k.len() > max_samples {
        &samples_16k[samples_16k.len() - max_samples..]
    } else {
        samples_16k
    };
    let normalized = normalize_pcm_16k(raw_slice);
    let slice = normalized.as_slice();

    let window = hanning_window();
    let mut ring_pcm = vec![0i16; FFT_SIZE];
    let mut ring_pcm_pos = 0usize;

    let mut fft_outputs: Vec<Vec<f64>> = vec![vec![0.0; HALF_FFT]; RING_CAP];
    let mut fft_pos = 0usize;
    let mut fft_count = 0usize;

    let mut spread_outputs: Vec<Vec<f64>> = vec![vec![0.0; HALF_FFT]; RING_CAP];
    let mut spread_pos = 0usize;
    let mut spread_count = 0usize;

    let mut band_peaks: BTreeMap<u32, Vec<FrequencyPeak>> = BTreeMap::new();
    let mut re = vec![0.0f64; FFT_SIZE];
    let mut im = vec![0.0f64; FFT_SIZE];

    let chunks = slice.len() / HOP_SIZE;
    for c in 0..chunks {
        let base = c * HOP_SIZE;
        for &sample in &slice[base..base + HOP_SIZE] {
            ring_pcm[ring_pcm_pos] = sample;
            ring_pcm_pos = (ring_pcm_pos + 1) % FFT_SIZE;
        }
        for i in 0..FFT_SIZE {
            let idx = (ring_pcm_pos + i) % FFT_SIZE;
            re[i] = (ring_pcm[idx] as f64) * window[i];
            im[i] = 0.0;
        }
        fft_in_place(&mut re, &mut im);

        let cur_fft = &mut fft_outputs[fft_pos];
        for bin in 0..HALF_FFT {
            let mag_sq = (re[bin] * re[bin] + im[bin] * im[bin]) / ((1u32 << 17) as f64);
            cur_fft[bin] = mag_sq.max(1e-10);
        }
        let latest_fft_idx = fft_pos;
        fft_pos = (fft_pos + 1) % RING_CAP;
        fft_count += 1;

        let mut spread_last = fft_outputs[latest_fft_idx].clone();
        for pos in 0..(HALF_FFT - 2) {
            let max = spread_last[pos]
                .max(spread_last[pos + 1])
                .max(spread_last[pos + 2]);
            spread_last[pos] = max;
        }
        for back in [1usize, 3, 6] {
            if spread_count >= back {
                let target_idx = (spread_pos + RING_CAP - back) % RING_CAP;
                let target = &mut spread_outputs[target_idx];
                for pos in 0..HALF_FFT {
                    if spread_last[pos] > target[pos] {
                        target[pos] = spread_last[pos];
                    }
                }
            }
        }
        spread_outputs[spread_pos] = spread_last;
        spread_pos = (spread_pos + 1) % RING_CAP;
        spread_count += 1;

        if fft_count >= 46 && spread_count >= 53 {
            let idx_m46 = (fft_pos + RING_CAP - 46) % RING_CAP;
            let idx_m49 = (spread_pos + RING_CAP - 49) % RING_CAP;
            let fft_m46 = &fft_outputs[idx_m46];
            let spread_m49 = &spread_outputs[idx_m49];
            let fft_pass_number = (fft_count - 46) as u32;

            for bin_pos in 10..1015usize {
                let val = fft_m46[bin_pos];
                if val < 1.0 / 64.0 || val < spread_m49[bin_pos - 1] {
                    continue;
                }
                let mut max_neighbor = 0.0f64;
                for offset in [-10isize, -7, -4, -3, 1, 2, 5, 8] {
                    let nb = (bin_pos as isize + offset) as usize;
                    if spread_m49[nb] > max_neighbor {
                        max_neighbor = spread_m49[nb];
                    }
                }
                if val <= max_neighbor {
                    continue;
                }
                let mut max_other = max_neighbor;
                for other_off in [
                    -53isize, -45, 165, 172, 179, 186, 193, 200, 214, 221, 228, 235, 242, 249,
                ] {
                    let t_idx =
                        ((spread_pos as isize + other_off).rem_euclid(RING_CAP as isize)) as usize;
                    let v = spread_outputs[t_idx][bin_pos - 1];
                    if v > max_other {
                        max_other = v;
                    }
                }
                if val <= max_other {
                    continue;
                }

                let peak_mag = val.ln().max(1.0 / 64.0) * 1477.3 + 6144.0;
                let peak_before = fft_m46[bin_pos - 1].ln().max(1.0 / 64.0) * 1477.3 + 6144.0;
                let peak_after = fft_m46[bin_pos + 1].ln().max(1.0 / 64.0) * 1477.3 + 6144.0;
                let var1 = peak_mag * 2.0 - peak_before - peak_after;
                if var1.abs() < 1e-6 {
                    continue;
                }
                let var2 = (peak_after - peak_before) * 32.0 / var1;
                let corrected_bin = (bin_pos as i32) * 64 + (var2 as i32);
                if corrected_bin <= 0 || corrected_bin > u16::MAX as i32 {
                    continue;
                }
                let freq_hz = (corrected_bin as f64) * (16000.0 / 2.0 / 1024.0 / 64.0);
                let band_id = if (250.0..520.0).contains(&freq_hz) {
                    0u32
                } else if (520.0..1450.0).contains(&freq_hz) {
                    1u32
                } else if (1450.0..3500.0).contains(&freq_hz) {
                    2u32
                } else if (3500.0..=5500.0).contains(&freq_hz) {
                    3u32
                } else {
                    continue;
                };

                band_peaks.entry(band_id).or_default().push(FrequencyPeak {
                    fft_pass_number,
                    peak_magnitude: peak_mag.clamp(0.0, u16::MAX as f64) as u16,
                    corrected_peak_freq_bin: corrected_bin as u16,
                });
            }
        }
    }

    let total_peaks: usize = band_peaks.values().map(|v| v.len()).sum();
    if total_peaks < 8 {
        return Err("未检测到足够的音乐特征（声音可能过小或为静音）".into());
    }

    let mut contents = Vec::<u8>::new();
    for (&band_id, peaks) in &band_peaks {
        if peaks.is_empty() {
            continue;
        }
        let mut band_buf = Vec::<u8>::new();
        let mut last_pass = 0u32;
        for peak in peaks {
            let mut diff = peak.fft_pass_number.saturating_sub(last_pass);
            if diff >= 255 {
                band_buf.push(0xFF);
                band_buf.extend_from_slice(&peak.fft_pass_number.to_le_bytes());
                diff = 0;
            }
            band_buf.push(diff as u8);
            band_buf.extend_from_slice(&peak.peak_magnitude.to_le_bytes());
            band_buf.extend_from_slice(&peak.corrected_peak_freq_bin.to_le_bytes());
            last_pass = peak.fft_pass_number;
        }
        let payload_len = band_buf.len() as u32;
        while !band_buf.len().is_multiple_of(4) {
            band_buf.push(0);
        }
        contents.extend_from_slice(&(0x6003_0040u32 + band_id).to_le_bytes());
        contents.extend_from_slice(&payload_len.to_le_bytes());
        contents.extend_from_slice(&band_buf);
    }

    let size_minus_header = (contents.len() + 8) as u32;
    let num_samples_field = (slice.len() as u32).saturating_add((16000.0 * 0.24) as u32);
    let mut buf = Vec::with_capacity(56 + contents.len());
    buf.extend_from_slice(&0xCAFE_2580u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&size_minus_header.to_le_bytes());
    buf.extend_from_slice(&0x9411_9C00u32.to_le_bytes());
    buf.extend_from_slice(&[0u8; 12]);
    buf.extend_from_slice(&(3u32 << 27).to_le_bytes());
    buf.extend_from_slice(&[0u8; 8]);
    buf.extend_from_slice(&num_samples_field.to_le_bytes());
    buf.extend_from_slice(&((15u32 << 19) + 0x40000).to_le_bytes());
    buf.extend_from_slice(&0x4000_0000u32.to_le_bytes());
    buf.extend_from_slice(&size_minus_header.to_le_bytes());
    buf.extend_from_slice(&contents);

    let crc = crc32_ieee(&buf[8..]);
    buf[4..8].copy_from_slice(&crc.to_le_bytes());

    let encoded = base64::engine::general_purpose::STANDARD.encode(&buf);
    let sample_ms = ((slice.len() as u64) * 1000) / (TARGET_SAMPLE_RATE as u64);
    Ok((
        format!("data:audio/vnd.shazam.sig;base64,{encoded}"),
        sample_ms,
        total_peaks,
    ))
}

static SHAZAM_NEXT_ALLOWED_SECS: AtomicU64 = AtomicU64::new(0);

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub(crate) fn is_rate_limited() -> bool {
    unix_now_secs() < SHAZAM_NEXT_ALLOWED_SECS.load(Ordering::Acquire)
}

/// 将 16kHz 单声道 PCM 发送至 Shazam 发现接口（带全局限流保护）。
pub(crate) async fn recognize_pcm_16k(
    http: &crate::infrastructure::http::Http,
    samples_16k: &[i16],
) -> Result<Option<RecognizedMetadata>, String> {
    let now_secs = unix_now_secs();
    if now_secs < SHAZAM_NEXT_ALLOWED_SECS.load(Ordering::Acquire) {
        return Ok(None);
    }
    SHAZAM_NEXT_ALLOWED_SECS.store(now_secs + 12, Ordering::Release);

    let (uri, sample_ms, total_peaks) = build_signature_uri(samples_16k)?;
    let uuid1 = uuid::Uuid::new_v4().hyphenated().to_string().to_uppercase();
    let uuid2 = uuid::Uuid::new_v4().hyphenated().to_string().to_uppercase();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let url = format!(
        "https://amp.shazam.com/discovery/v5/zh-CN/CN/iphone/-/tag/{uuid1}/{uuid2}?sync=true&webv3=true&sampling=true&connected=&shazamapiversion=v3&sharehub=true&hubv5minorversion=v5.1&hidelb=true&video=v3"
    );
    let body = serde_json::json!({
        "timezone": "Asia/Shanghai",
        "signature": { "uri": uri, "samplems": sample_ms },
        "timestamp": now_ms,
        "context": {},
        "geolocation": {},
    });

    let parsed = crate::infrastructure::http::checked_url(&url)?;
    let response = http
        .client(&parsed)
        .post(parsed)
        .header("Content-Type", "application/json")
        .header("Content-Language", "zh-CN")
        .header(
            "User-Agent",
            "Dalvik/2.1.0 (Linux; U; Android 10; Pixel 4 Build/QQ3A.200805.001)",
        )
        .timeout(Duration::from_secs(12))
        .json(&body)
        .send()
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("recognition.shazam.request", &error);
            "识曲服务请求失败".to_string()
        })?;

    if response.status().as_u16() == 429 {
        SHAZAM_NEXT_ALLOWED_SECS.store(unix_now_secs() + 300, Ordering::Release);
        log::warn!(target: "nons::recognition", "operation=shazam.rate_limited cooldown=300s");
        return Ok(None);
    }

    let text = response
        .text()
        .await
        .map_err(|error| format!("识曲响应读取失败：{error}"))?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
        crate::infrastructure::diagnostics::warn("recognition.shazam.parse", &error);
        format!("识曲响应解析失败：{error}")
    })?;

    let Some(track) = value.get("track") else {
        log::info!(
            target: "nons::recognition",
            "operation=shazam.match result=miss peaks={total_peaks} sample_ms={sample_ms}"
        );
        return Ok(None);
    };
    let title = track
        .get("title")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if title.is_empty() {
        return Ok(None);
    }
    let artist = track
        .get("subtitle")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let cover = track
        .pointer("/images/coverarthq")
        .or_else(|| track.pointer("/images/coverart"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let mut album = String::new();
    if let Some(sections) = track.get("sections").and_then(|x| x.as_array()) {
        for section in sections {
            if let Some(metadata) = section.get("metadata").and_then(|x| x.as_array()) {
                for item in metadata {
                    let key = item.get("title").and_then(|x| x.as_str()).unwrap_or("");
                    if key.eq_ignore_ascii_case("Album") || key == "专辑" {
                        if let Some(text) = item.get("text").and_then(|x| x.as_str()) {
                            album = text.trim().to_string();
                            break;
                        }
                    }
                }
            }
            if !album.is_empty() {
                break;
            }
        }
    }
    Ok(Some(RecognizedMetadata {
        title,
        artist,
        album,
        cover: (!cover.is_empty()).then_some(cover),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_rejects_short_audio() {
        assert!(build_signature_uri(&[0i16; 100]).is_err());
    }
}
