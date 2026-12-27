//! 网易云音乐音频指纹（`hyai_1.2.0_client_1.0.0` 协议）与匹配请求。
//!
//! 算法移植自 RustMusic（Apache-2.0），见 `RUSTMUSIC-LICENSE.txt`。
//!
//! 流程：16kHz 单声道 PCM → 抗混叠低通 + 2:1 抽取到 8kHz → 2048 点汉明窗 FFT
//! （步长 160 = 20ms）→ 对数幅度谱 → 去均值 → 3×3 局部极大值 → 邻域干扰过滤
//! → 竞争抑制 → 序列化 → zlib → PKCS#7 → AES-128-ECB → Base64。

use std::f64::consts::PI;
use std::io::Write;
use std::time::Duration;

use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
use aes::Aes128;
use base64::Engine as _;
use flate2::{write::ZlibEncoder, Compression};

use super::dsp::fft_in_place;
use super::types::RecognizedMetadata;

const AFP_SAMPLE_RATE: usize = 8_000;
const FFT_SIZE: usize = 2048;
const HOP_SIZE: usize = 160;
const BIN_START: usize = 25;
const BIN_END: usize = 1023;
const NUM_BINS: usize = BIN_END - BIN_START + 1;
const LOG_FLOOR: f32 = 1.119_209_3e-6;
const VERSION_STR: &[u8] = b"hyai_1.2.0_client_1.0.0";
const AES_KEY: &[u8; 16] = b"4B97221F27F02907";
const MATCH_URL: &str = "https://interface.music.163.com/api/music/audio/match";
const SUPPORTED_BUCKETS: &[usize] = &[2, 3, 4, 6, 9, 12, 15];

/// 网易云识别命中结果。
pub(crate) struct AfpHit {
    pub meta: RecognizedMetadata,
    /// 网易云曲目 ID，宿主只作为不透明引用交给适配器解析。
    pub song_id: Option<i64>,
}

/// 16kHz i16 单声道 → 8kHz f32（15 抽头汉宁窗 sinc 低通 + 2:1 抽取）。
fn downsample_16k_to_8k(samples_16k: &[i16]) -> Vec<f32> {
    if samples_16k.len() < 2 {
        return Vec::new();
    }
    const TAPS: usize = 15;
    const HALF: usize = TAPS / 2;
    let mut kernel = [0.0f32; TAPS];
    let fc = 0.225f64;
    let mut sum = 0.0f64;
    for (i, slot) in kernel.iter_mut().enumerate() {
        let n = (i as f64) - (HALF as f64);
        let sinc = if n.abs() < 1e-9 {
            2.0 * fc
        } else {
            (2.0 * PI * fc * n).sin() / (PI * n)
        };
        let win = 0.5 * (1.0 - (2.0 * PI * (i as f64) / ((TAPS - 1) as f64)).cos());
        let weight = sinc * win;
        *slot = weight as f32;
        sum += weight;
    }
    let inv = (1.0 / sum) as f32;
    for coeff in &mut kernel {
        *coeff *= inv;
    }

    let out_len = samples_16k.len() / 2;
    let mut out = Vec::with_capacity(out_len);
    let len = samples_16k.len();
    for o in 0..out_len {
        let center = o * 2;
        let mut acc = 0.0f32;
        for (k_idx, &coeff) in kernel.iter().enumerate() {
            let idx = (center as isize + k_idx as isize - HALF as isize)
                .clamp(0, (len - 1) as isize) as usize;
            acc += (samples_16k[idx] as f32 / 32768.0) * coeff;
        }
        out.push(acc);
    }
    out
}

/// 按服务端支持的时长档位对齐 8kHz 片段（保留完整片段，间隙补零）。
fn adapt_clip_8k(pcm_8k: &[f32]) -> Result<(Vec<f32>, usize), String> {
    let min_samples = (AFP_SAMPLE_RATE as f64 * 1.6) as usize;
    if pcm_8k.len() < min_samples {
        return Err("采集到的音频过短".into());
    }
    let max_samples = AFP_SAMPLE_RATE * 16;
    let slice = if pcm_8k.len() > max_samples {
        &pcm_8k[pcm_8k.len() - max_samples..]
    } else {
        pcm_8k
    };
    let dur_sec = (slice.len() as f64) / (AFP_SAMPLE_RATE as f64);

    let mut best_bucket: Option<(usize, f64)> = None;
    for &bucket in SUPPORTED_BUCKETS {
        let diff = (dur_sec - bucket as f64).abs();
        if diff <= 0.98 {
            match best_bucket {
                None => best_bucket = Some((bucket, diff)),
                Some((prev_bucket, prev_diff)) => {
                    if diff < prev_diff - 1e-6
                        || ((diff - prev_diff).abs() <= 1e-6 && bucket > prev_bucket)
                    {
                        best_bucket = Some((bucket, diff));
                    }
                }
            }
        }
    }
    if let Some((bucket, _)) = best_bucket {
        return Ok((slice.to_vec(), bucket));
    }

    for &bucket in SUPPORTED_BUCKETS {
        if (bucket as f64) > dur_sec {
            let target_sec = ((bucket as f64) - 0.9).max(dur_sec);
            let target_len = (target_sec * AFP_SAMPLE_RATE as f64).ceil() as usize;
            let mut padded = Vec::with_capacity(target_len);
            padded.extend_from_slice(slice);
            padded.resize(target_len, 0.0);
            return Ok((padded, bucket));
        }
    }

    Ok((slice.to_vec(), 15))
}

#[derive(Clone, Copy, Debug)]
struct AfpPeak {
    bin: i32,
    frame: i32,
    level: f32,
}

fn hamming_window() -> Vec<f64> {
    (0..FFT_SIZE)
        .map(|n| 0.54 - 0.46 * (2.0 * PI * (n as f64) / ((FFT_SIZE - 1) as f64)).cos())
        .collect()
}

/// 由 16kHz 单声道 i16 PCM 生成指纹。返回（Base64 指纹、时长档位秒、峰值数量）。
pub(crate) fn build_fingerprint(samples_16k: &[i16]) -> Result<(String, usize, usize), String> {
    let mut raw_8k = downsample_16k_to_8k(samples_16k);
    let peak = raw_8k.iter().fold(0.0f32, |max, &x| max.max(x.abs()));
    if peak > 1e-4 && peak < 0.25 {
        let gain = (0.75 / peak).min(32.0);
        for x in &mut raw_8k {
            *x = (*x * gain).clamp(-1.0, 1.0);
        }
    }
    let (pcm_8k, bucket_sec) = adapt_clip_8k(&raw_8k)?;
    if pcm_8k.len() < FFT_SIZE {
        return Err("采集到的音频过短".into());
    }

    let num_frames = (pcm_8k.len() - FFT_SIZE) / HOP_SIZE + 1;
    if num_frames < 5 {
        return Err("采集到的音频过短".into());
    }

    let window = hamming_window();
    let mut re = vec![0.0f64; FFT_SIZE];
    let mut im = vec![0.0f64; FFT_SIZE];

    let mut mat = vec![0.0f32; NUM_BINS * num_frames];
    let mut sum_f64 = 0.0f64;

    for t in 0..num_frames {
        let base = t * HOP_SIZE;
        for i in 0..FFT_SIZE {
            re[i] = (pcm_8k[base + i] as f64) * window[i];
            im[i] = 0.0;
        }
        fft_in_place(&mut re, &mut im);
        for b in 0..NUM_BINS {
            let k = BIN_START + b;
            let mag = (re[k] * re[k] + im[k] * im[k]).sqrt() as f32;
            let v = mag.max(LOG_FLOOR).ln();
            mat[b * num_frames + t] = v;
            sum_f64 += v as f64;
        }
    }

    let mean = (sum_f64 / (mat.len() as f64)) as f32;
    for value in &mut mat {
        *value -= mean;
    }

    let mut candidates: Vec<(usize, usize, f32)> = Vec::new();
    for b in 1..(NUM_BINS - 1) {
        let row_prev = (b - 1) * num_frames;
        let row_curr = b * num_frames;
        let row_next = (b + 1) * num_frames;
        let mut t = 1usize;
        while t + 1 < num_frames {
            let v = mat[row_curr + t];
            let neighbours = [
                mat[row_prev + t - 1],
                mat[row_prev + t],
                mat[row_prev + t + 1],
                mat[row_curr + t - 1],
                mat[row_curr + t + 1],
                mat[row_next + t - 1],
                mat[row_next + t],
                mat[row_next + t + 1],
            ];
            let is_max =
                v > 0.0 && neighbours.iter().all(|&n| v >= n) && neighbours.iter().any(|&n| v > n);
            if is_max {
                candidates.push((b, t, v));
                t += 2;
            } else {
                t += 1;
            }
        }
    }

    let mut peaks: Vec<AfpPeak> = Vec::new();
    for (b, t, v) in candidates {
        let b0 = b.saturating_sub(10);
        let b1 = (b + 10).min(NUM_BINS - 1);
        let t0 = t.saturating_sub(5);
        let t1 = (t + 5).min(num_frames - 1);
        let mut nb_sum = 0.0f64;
        let mut nb_cnt = 0usize;
        for nb in b0..=b1 {
            let row = nb * num_frames;
            for nt in t0..=t1 {
                nb_sum += mat[row + nt] as f64;
                nb_cnt += 1;
            }
        }
        let nb_mean = (nb_sum / (nb_cnt.max(1) as f64)) as f32;
        if !(nb_mean > 2.0 || (v - nb_mean) > 1.0) {
            continue;
        }

        let rb0 = b.saturating_sub(30);
        let rb1 = (b + 30).min(NUM_BINS - 1);
        let rt0 = t.saturating_sub(8);
        let rt1 = (t + 8).min(num_frames - 1);
        let mut suppressed = false;
        'rival: for nb in rb0..=rb1 {
            let row = nb * num_frames;
            for nt in rt0..=rt1 {
                if mat[row + nt] > v {
                    suppressed = true;
                    break 'rival;
                }
            }
        }
        if !suppressed {
            peaks.push(AfpPeak {
                bin: (b + BIN_START) as i32,
                frame: t as i32,
                level: v,
            });
        }
    }

    if peaks.len() < 4 {
        return Err("未检测到足够的音乐特征（声音可能过小或为静音）".into());
    }

    peaks.sort_by_key(|p| (p.frame, p.bin));

    let duration_f32 = (pcm_8k.len() as f32) / (AFP_SAMPLE_RATE as f32);
    let mut plain = Vec::with_capacity(80 + peaks.len() * 12);
    plain.extend_from_slice(&(VERSION_STR.len() as u32).to_le_bytes());
    plain.extend_from_slice(VERSION_STR);
    plain.extend_from_slice(&0u32.to_le_bytes());
    plain.extend_from_slice(&0.0f32.to_le_bytes());
    plain.extend_from_slice(&duration_f32.to_le_bytes());
    plain.extend_from_slice(b"FPVER");
    plain.extend_from_slice(&(VERSION_STR.len() as u32).to_le_bytes());
    plain.extend_from_slice(VERSION_STR);
    plain.extend_from_slice(b"Peak");
    plain.extend_from_slice(&(peaks.len() as u32).to_le_bytes());
    for peak in &peaks {
        plain.extend_from_slice(&peak.bin.to_le_bytes());
        plain.extend_from_slice(&peak.frame.to_le_bytes());
        plain.extend_from_slice(&peak.level.to_le_bytes());
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&plain)
        .map_err(|error| format!("zlib 写入失败：{error}"))?;
    let mut compressed = encoder
        .finish()
        .map_err(|error| format!("zlib 结束失败：{error}"))?;

    let pad = 16 - (compressed.len() % 16);
    compressed.extend(std::iter::repeat_n(pad as u8, pad));
    let cipher = Aes128::new(GenericArray::from_slice(AES_KEY));
    for chunk in compressed.chunks_exact_mut(16) {
        cipher.encrypt_block(GenericArray::from_mut_slice(chunk));
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode(&compressed);
    Ok((encoded, bucket_sec, peaks.len()))
}

fn form_encode(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// 将 16kHz 单声道 PCM 指纹提交到网易云识曲接口。
pub(crate) async fn recognize_pcm_16k(
    http: &crate::infrastructure::http::Http,
    samples_16k: &[i16],
) -> Result<Option<AfpHit>, String> {
    let (fingerprint, bucket_sec, peak_count) = build_fingerprint(samples_16k)?;
    let session_id = uuid::Uuid::new_v4().simple().to_string();
    let body = format!(
        "sessionId={}&algorithmCode=shazam_v2&duration={}&rawdata={}&times=2&decrypt=1",
        form_encode(&session_id),
        bucket_sec,
        form_encode(&fingerprint),
    );
    let url = crate::infrastructure::http::checked_url(MATCH_URL)?;
    let response = http
        .client(&url)
        .post(url)
        .header("Accept", "*/*")
        .header("Accept-Language", "zh-CN,zh-TW;q=0.9,zh;q=0.8")
        .header("Cache-Control", "no-cache")
        .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
        .header("Pragma", "no-cache")
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        )
        .timeout(Duration::from_secs(10))
        .body(body)
        .send()
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("recognition.afp.request", &error);
            "网易云识曲请求失败".to_string()
        })?;

    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("网易云识曲响应读取失败：{error}"))?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
        crate::infrastructure::diagnostics::warn("recognition.afp.parse", &error);
        format!("网易云识曲响应解析失败：{error}")
    })?;
    if !status.is_success() || value["code"].as_i64() != Some(200) {
        crate::infrastructure::diagnostics::warn(
            "recognition.afp.status",
            format!(
                "status={} code={}",
                status.as_u16(),
                value["code"].as_i64().unwrap_or(-1)
            ),
        );
        return Err(format!(
            "网易云识曲返回异常 code {}",
            value["code"].as_i64().unwrap_or(-1)
        ));
    }

    let results = value["data"]["result"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if results.is_empty() {
        log::info!(
            target: "nons::recognition",
            "operation=afp.match result=miss peaks={peak_count} bucket={bucket_sec}s"
        );
        return Ok(None);
    }

    let song = &results[0]["song"];
    let title = song["name"].as_str().unwrap_or("").trim().to_string();
    if title.is_empty() {
        return Ok(None);
    }

    let artists: Vec<String> = song["artists"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|artist| artist["name"].as_str().map(|name| name.trim().to_string()))
                .filter(|name| !name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let artist = artists.join(" / ");

    let album_name = song["album"]["name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let raw_cover = song["album"]["picUrl"]
        .as_str()
        .or_else(|| song["album"]["blurPicUrl"].as_str())
        .unwrap_or("")
        .trim();
    let cover = raw_cover
        .strip_prefix("http://")
        .map(|rest| format!("https://{rest}"))
        .unwrap_or_else(|| raw_cover.to_string());
    let song_id = song["id"].as_i64().filter(|id| *id > 0);

    Ok(Some(AfpHit {
        meta: RecognizedMetadata {
            title,
            artist,
            album: album_name,
            cover: (!cover.is_empty()).then_some(cover),
        },
        song_id,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapt_clip_keeps_supported_bucket() {
        let pcm = vec![0.0f32; AFP_SAMPLE_RATE * 3];
        let (adapted, bucket) = adapt_clip_8k(&pcm).unwrap();
        assert_eq!(bucket, 3);
        assert_eq!(adapted.len(), pcm.len());
    }

    #[test]
    fn adapt_clip_pads_gap_to_next_bucket() {
        let pcm = vec![0.0f32; AFP_SAMPLE_RATE * 7 + AFP_SAMPLE_RATE / 2];
        let (adapted, bucket) = adapt_clip_8k(&pcm).unwrap();
        assert_eq!(bucket, 9);
        assert!(adapted.len() > pcm.len());
    }

    #[test]
    fn adapt_clip_rejects_too_short() {
        let pcm = vec![0.0f32; AFP_SAMPLE_RATE];
        assert!(adapt_clip_8k(&pcm).is_err());
    }
}
