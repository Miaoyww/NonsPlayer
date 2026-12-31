//! Lock-free, zero-allocation real-time DSP building blocks for the CPAL mixer thread.
//!
//! Signal chain:
//! - Per-voice: loudness normalization gain -> optional transition 3-band EQ envelope
//! - Crossfade mix: `linear` / `equalPower` / `sCurve`
//! - Master bus: master volume -> preamp -> up to 16 generic biquad EQ/filter bands -> zero-latency soft peak limiter -> clamp(-1, 1)
//!
//! Parameter changes enter via `ArrayQueue` snapshots and are retired back to the control plane
//! so neither allocation nor deallocation happens inside the real-time audio callback.

use biquad::{Biquad, Coefficients, DirectForm1, ToHertz, Type};
use serde::{Deserialize, Serialize};

pub const MAX_DSP_BANDS: usize = 16;
pub const MAX_DSP_CHANNELS: usize = 32;
pub const MAX_CROSSFADE_MS: u32 = 15_000;
pub const MIN_TARGET_LUFS: f32 = -23.0;
pub const MAX_TARGET_LUFS: f32 = -9.0;
pub const MIN_PREAMP_DB: f32 = -12.0;
pub const MAX_PREAMP_DB: f32 = 12.0;
pub const MIN_FILTER_FREQ_HZ: f32 = 20.0;
pub const MAX_FILTER_FREQ_HZ: f32 = 20_000.0;
pub const MIN_FILTER_Q: f32 = 0.1;
pub const MAX_FILTER_Q: f32 = 18.0;
pub const MIN_FILTER_GAIN_DB: f32 = -24.0;
pub const MAX_FILTER_GAIN_DB: f32 = 24.0;
pub const MIN_LIMITER_CEILING_DB: f32 = -6.0;
pub const MAX_LIMITER_CEILING_DB: f32 = 0.0;

pub const GRAPHIC_EQ_10_FREQS_HZ: [f32; 10] = [
    31.5, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
pub const GRAPHIC_EQ_10_Q: f32 = 1.414;

/// Extension seam for future master-bus effects (echo, reverb, compressor, stereo widener).
#[allow(dead_code)]
pub(super) trait EffectSlot: Send {
    fn reset(&mut self);
    fn process_frame(&mut self, frame: &mut [f32], channels: usize);
}

pub use crate::model::CrossfadeCurve;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LoudnessMode {
    #[default]
    Off,
    Track,
    Album,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct LoudnessOptions {
    pub mode: LoudnessMode,
    pub target_lufs: f32,
    pub preamp_db: f32,
    pub prevent_clipping: bool,
}

impl Default for LoudnessOptions {
    fn default() -> Self {
        Self {
            mode: LoudnessMode::Off,
            target_lufs: -14.0,
            preamp_db: 0.0,
            prevent_clipping: true,
        }
    }
}

impl LoudnessOptions {
    pub fn validate(&self) -> Result<(), String> {
        if !self.target_lufs.is_finite()
            || !(MIN_TARGET_LUFS..=MAX_TARGET_LUFS).contains(&self.target_lufs)
        {
            return Err(format!(
                "targetLufs 必须介于 {MIN_TARGET_LUFS} 和 {MAX_TARGET_LUFS}"
            ));
        }
        if !self.preamp_db.is_finite() || !(MIN_PREAMP_DB..=MAX_PREAMP_DB).contains(&self.preamp_db)
        {
            return Err(format!(
                "preampDb 必须介于 {MIN_PREAMP_DB} 和 {MAX_PREAMP_DB}"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum FilterKind {
    #[default]
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    BandPass,
    Notch,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FilterBand {
    pub enabled: bool,
    pub kind: FilterKind,
    pub freq_hz: f32,
    pub q: f32,
    pub gain_db: f32,
}

impl Default for FilterBand {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: FilterKind::Peak,
            freq_hz: 1000.0,
            q: GRAPHIC_EQ_10_Q,
            gain_db: 0.0,
        }
    }
}

impl FilterBand {
    pub fn validate(&self) -> Result<(), String> {
        if !self.freq_hz.is_finite()
            || !(MIN_FILTER_FREQ_HZ..=MAX_FILTER_FREQ_HZ).contains(&self.freq_hz)
        {
            return Err(format!(
                "freqHz 必须介于 {MIN_FILTER_FREQ_HZ} 和 {MAX_FILTER_FREQ_HZ}"
            ));
        }
        if !self.q.is_finite() || !(MIN_FILTER_Q..=MAX_FILTER_Q).contains(&self.q) {
            return Err(format!("q 必须介于 {MIN_FILTER_Q} 和 {MAX_FILTER_Q}"));
        }
        if !self.gain_db.is_finite()
            || !(MIN_FILTER_GAIN_DB..=MAX_FILTER_GAIN_DB).contains(&self.gain_db)
        {
            return Err(format!(
                "gainDb 必须介于 {MIN_FILTER_GAIN_DB} 和 {MAX_FILTER_GAIN_DB}"
            ));
        }
        Ok(())
    }

    pub fn is_noop(&self) -> bool {
        !self.enabled
            || (matches!(
                self.kind,
                FilterKind::Peak | FilterKind::LowShelf | FilterKind::HighShelf
            ) && self.gain_db.abs() < 0.01)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioDspOptions {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands: Vec<FilterBand>,
    pub limiter_enabled: bool,
    pub limiter_ceiling_db: f32,
    pub loudness: LoudnessOptions,
}

impl Default for AudioDspOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands: Vec::new(),
            limiter_enabled: true,
            limiter_ceiling_db: -0.5,
            loudness: LoudnessOptions::default(),
        }
    }
}

impl AudioDspOptions {
    pub fn validate(&self) -> Result<(), String> {
        if !self.preamp_db.is_finite() || !(MIN_PREAMP_DB..=MAX_PREAMP_DB).contains(&self.preamp_db)
        {
            return Err(format!(
                "preampDb 必须介于 {MIN_PREAMP_DB} 和 {MAX_PREAMP_DB}"
            ));
        }
        if self.bands.len() > MAX_DSP_BANDS {
            return Err(format!("EQ/滤波频段数量最多支持 {MAX_DSP_BANDS} 段"));
        }
        for band in &self.bands {
            band.validate()?;
        }
        if !self.limiter_ceiling_db.is_finite()
            || !(MIN_LIMITER_CEILING_DB..=MAX_LIMITER_CEILING_DB).contains(&self.limiter_ceiling_db)
        {
            return Err(format!(
                "limiterCeilingDb 必须介于 {MIN_LIMITER_CEILING_DB} 和 {MAX_LIMITER_CEILING_DB}"
            ));
        }
        self.loudness.validate()?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransitionEqEnvelope {
    pub low_cut_db: f32,
    pub mid_cut_db: f32,
    pub high_cut_db: f32,
}

impl TransitionEqEnvelope {
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("lowCutDb", self.low_cut_db),
            ("midCutDb", self.mid_cut_db),
            ("highCutDb", self.high_cut_db),
        ] {
            if !value.is_finite() || !(0.0..=36.0).contains(&value) {
                return Err(format!("{name} 必须介于 0 和 36"));
            }
        }
        Ok(())
    }
}

/// One-shot transition plan validated against `(queueRevision, currentKey, nextKey)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransitionPlan {
    pub queue_revision: u64,
    pub current_key: String,
    pub next_key: String,
    pub target_ms: u64,
    pub cue_ms: u64,
    pub overlap_ms: u64,
    #[serde(default)]
    pub curve: CrossfadeCurve,
    #[serde(default)]
    pub out_gain_db: f32,
    #[serde(default)]
    pub in_gain_db: f32,
    #[serde(default)]
    pub out_eq: Option<TransitionEqEnvelope>,
    #[serde(default)]
    pub in_eq: Option<TransitionEqEnvelope>,
}

impl TransitionPlan {
    pub fn validate(&self) -> Result<(), String> {
        if self.current_key.trim().is_empty() || self.next_key.trim().is_empty() {
            return Err("过渡计划缺少有效的曲目标识".into());
        }
        if self.overlap_ms > u64::from(MAX_CROSSFADE_MS) {
            return Err(format!("overlapMs 不能超过 {MAX_CROSSFADE_MS}"));
        }
        for (name, value) in [
            ("outGainDb", self.out_gain_db),
            ("inGainDb", self.in_gain_db),
        ] {
            if !value.is_finite() || !(-24.0..=12.0).contains(&value) {
                return Err(format!("{name} 必须介于 -24 和 12"));
            }
        }
        if let Some(eq) = &self.out_eq {
            eq.validate()?;
        }
        if let Some(eq) = &self.in_eq {
            eq.validate()?;
        }
        Ok(())
    }
}

pub fn db_to_linear(db: f32) -> f32 {
    if !db.is_finite() {
        return 1.0;
    }
    10.0_f32.powf(db / 20.0)
}

pub fn compute_loudness_gain(
    options: LoudnessOptions,
    measured_lufs: Option<f32>,
    true_peak_db: Option<f32>,
    tag_gain_db: Option<f32>,
    tag_reference_lufs: Option<f32>,
    tag_peak_linear: Option<f32>,
) -> f32 {
    if options.mode == LoudnessMode::Off {
        return 1.0;
    }
    let raw_gain_db = if let Some(lufs) = measured_lufs.filter(|v| v.is_finite() && *v > -70.0) {
        options.target_lufs - lufs + options.preamp_db
    } else if let Some(gain_db) = tag_gain_db.filter(|v| v.is_finite()) {
        let reference = tag_reference_lufs
            .filter(|v| v.is_finite() && (-40.0..=0.0).contains(v))
            .unwrap_or(-18.0);
        let target_offset = options.target_lufs - reference;
        gain_db + target_offset + options.preamp_db
    } else {
        return 1.0;
    };
    let mut gain = db_to_linear(raw_gain_db.clamp(-24.0, 24.0));
    if options.prevent_clipping {
        let peak_linear = true_peak_db
            .filter(|v| v.is_finite())
            .map(db_to_linear)
            .or_else(|| tag_peak_linear.filter(|v| v.is_finite() && *v > 0.0));
        if let Some(peak) = peak_linear.filter(|p| *p > 0.0) {
            let max_gain = 1.0 / peak;
            if gain > max_gain {
                gain = max_gain;
            }
        }
    }
    if gain.is_finite() && gain > 0.0 {
        gain.clamp(0.0, 16.0)
    } else {
        1.0
    }
}

fn filter_coefficients(band: &FilterBand, sample_rate: u32) -> Option<Coefficients<f32>> {
    let rate = sample_rate.max(8_000) as f32;
    let nyquist = rate * 0.49;
    let freq = band
        .freq_hz
        .clamp(MIN_FILTER_FREQ_HZ, nyquist.max(MIN_FILTER_FREQ_HZ));
    let q = band.q.clamp(MIN_FILTER_Q, MAX_FILTER_Q);
    let kind = match band.kind {
        FilterKind::Peak => {
            Type::PeakingEQ(band.gain_db.clamp(MIN_FILTER_GAIN_DB, MAX_FILTER_GAIN_DB))
        }
        FilterKind::LowShelf => {
            Type::LowShelf(band.gain_db.clamp(MIN_FILTER_GAIN_DB, MAX_FILTER_GAIN_DB))
        }
        FilterKind::HighShelf => {
            Type::HighShelf(band.gain_db.clamp(MIN_FILTER_GAIN_DB, MAX_FILTER_GAIN_DB))
        }
        FilterKind::LowPass => Type::LowPass,
        FilterKind::HighPass => Type::HighPass,
        FilterKind::BandPass => Type::BandPass,
        FilterKind::Notch => Type::Notch,
    };
    Coefficients::<f32>::from_params(kind, rate.hz(), freq.hz(), q).ok()
}

/// Real-time snapshot copied safely onto the mixer thread via `RtCommand::SetDsp`.
#[derive(Clone, Debug)]
pub(super) struct DspSnapshot {
    pub enabled: bool,
    pub preamp_gain: f32,
    pub band_count: usize,
    pub bands: [FilterBand; MAX_DSP_BANDS],
    pub limiter_enabled: bool,
    pub limiter_ceiling_linear: f32,
}

impl DspSnapshot {
    pub fn from_options(options: &AudioDspOptions) -> Self {
        let mut bands = [FilterBand::default(); MAX_DSP_BANDS];
        let count = options.bands.len().min(MAX_DSP_BANDS);
        for (idx, band) in options.bands.iter().take(count).enumerate() {
            bands[idx] = *band;
        }
        Self {
            enabled: options.enabled,
            preamp_gain: db_to_linear(options.preamp_db.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB)),
            band_count: count,
            bands,
            limiter_enabled: options.limiter_enabled,
            limiter_ceiling_linear: db_to_linear(
                options
                    .limiter_ceiling_db
                    .clamp(MIN_LIMITER_CEILING_DB, MAX_LIMITER_CEILING_DB),
            ),
        }
    }
}

struct BiquadBand {
    active: bool,
    band: FilterBand,
    filters: [DirectForm1<f32>; MAX_DSP_CHANNELS],
}

impl BiquadBand {
    fn new(sample_rate: u32) -> Self {
        let band = FilterBand {
            enabled: false,
            ..FilterBand::default()
        };
        let coeffs =
            filter_coefficients(&band, sample_rate).expect("default biquad coefficients are valid");
        Self {
            active: false,
            band,
            filters: [DirectForm1::<f32>::new(coeffs); MAX_DSP_CHANNELS],
        }
    }

    fn update(&mut self, band: FilterBand, sample_rate: u32) {
        if band.is_noop() {
            self.active = false;
            self.band = band;
            return;
        }
        if self.active && self.band == band {
            return;
        }
        if let Some(coeffs) = filter_coefficients(&band, sample_rate) {
            if self.active {
                for filter in &mut self.filters {
                    filter.update_coefficients(coeffs);
                }
            } else {
                for filter in &mut self.filters {
                    *filter = DirectForm1::<f32>::new(coeffs);
                }
            }
            self.active = true;
            self.band = band;
        }
    }

    fn reset(&mut self) {
        for filter in &mut self.filters {
            filter.reset_state();
        }
    }

    #[inline]
    fn process(&mut self, channel: usize, sample: f32) -> f32 {
        if self.active && channel < MAX_DSP_CHANNELS {
            self.filters[channel].run(sample)
        } else {
            sample
        }
    }
}

/// Zero-latency adaptive peak limiter with gentle tanh soft-clipping safety above ceiling.
pub(super) struct SoftLimiter {
    enabled: bool,
    ceiling: f32,
    gain: f32,
    release_coeff: f32,
}

impl SoftLimiter {
    pub fn new(sample_rate: u32, enabled: bool, ceiling: f32) -> Self {
        let rate = sample_rate.max(8_000) as f32;
        // ~80ms smooth release back to unity gain.
        let release_coeff = (-1.0 / (0.080 * rate)).exp();
        Self {
            enabled,
            ceiling: ceiling.clamp(0.5, 1.0),
            gain: 1.0,
            release_coeff,
        }
    }

    pub fn configure(&mut self, sample_rate: u32, enabled: bool, ceiling: f32) {
        let rate = sample_rate.max(8_000) as f32;
        self.enabled = enabled;
        self.ceiling = ceiling.clamp(0.5, 1.0);
        self.release_coeff = (-1.0 / (0.080 * rate)).exp();
    }

    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.gain = 1.0;
    }

    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        if !self.enabled {
            return;
        }
        let mut peak = 0.0_f32;
        for &s in frame.iter() {
            peak = peak.max(s.abs());
        }
        let target = if peak > self.ceiling && peak > 0.0 {
            self.ceiling / peak
        } else {
            1.0
        };
        if target < self.gain {
            // Zero-latency instant attack prevents transient overshoots.
            self.gain = target;
        } else {
            self.gain = self.release_coeff * self.gain + (1.0 - self.release_coeff) * target;
        }
        for sample in frame.iter_mut() {
            let scaled = *sample * self.gain;
            *sample = if scaled.abs() > self.ceiling {
                // Soft-knee safety curve keeps peaks bounded below 1.0.
                let over = (scaled.abs() - self.ceiling) / (1.0 - self.ceiling).max(1e-4);
                let limited = self.ceiling + (1.0 - self.ceiling) * over.tanh();
                scaled.signum() * limited
            } else {
                scaled
            };
        }
    }
}

/// Zero-allocation master DSP chain owned exclusively by `Mixer`.
pub(super) struct MasterDspChain {
    sample_rate: u32,
    enabled: bool,
    wet: f32,
    wet_step: f32,
    preamp_gain: f32,
    target_preamp_gain: f32,
    preamp_coeff: f32,
    band_count: usize,
    bands: [BiquadBand; MAX_DSP_BANDS],
    limiter: SoftLimiter,
    dry_scratch: [f32; MAX_DSP_CHANNELS],
}

impl MasterDspChain {
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(8_000);
        Self {
            sample_rate: rate,
            enabled: false,
            wet: 0.0,
            wet_step: 1.0 / (0.010 * rate as f32),
            preamp_gain: 1.0,
            target_preamp_gain: 1.0,
            preamp_coeff: (-1.0 / (0.005 * rate as f32)).exp(),
            band_count: 0,
            bands: std::array::from_fn(|_| BiquadBand::new(rate)),
            limiter: SoftLimiter::new(rate, true, db_to_linear(-0.5)),
            dry_scratch: [0.0; MAX_DSP_CHANNELS],
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let rate = sample_rate.max(8_000);
        if self.sample_rate == rate {
            return;
        }
        self.sample_rate = rate;
        self.wet_step = 1.0 / (0.010 * rate as f32);
        self.preamp_coeff = (-1.0 / (0.005 * rate as f32)).exp();
        for band in &mut self.bands[..self.band_count] {
            let current = band.band;
            band.update(current, rate);
        }
        self.limiter
            .configure(rate, self.limiter.enabled, self.limiter.ceiling);
    }

    pub fn apply_snapshot(&mut self, snapshot: &DspSnapshot) {
        let was_enabled = self.enabled;
        self.enabled = snapshot.enabled;
        self.target_preamp_gain = snapshot.preamp_gain;
        if !was_enabled && self.enabled {
            self.preamp_gain = snapshot.preamp_gain;
        }
        self.band_count = snapshot.band_count.min(MAX_DSP_BANDS);
        for i in 0..self.band_count {
            self.bands[i].update(snapshot.bands[i], self.sample_rate);
        }
        for i in self.band_count..MAX_DSP_BANDS {
            self.bands[i].active = false;
        }
        if !was_enabled && self.enabled {
            for band in &mut self.bands[..self.band_count] {
                band.reset();
            }
        }
        self.limiter.configure(
            self.sample_rate,
            snapshot.limiter_enabled,
            snapshot.limiter_ceiling_linear,
        );
    }

    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let preamp_active =
            (self.preamp_gain - 1.0).abs() > 1e-4 || (self.target_preamp_gain - 1.0).abs() > 1e-4;
        let target_wet = if self.enabled && (self.band_count > 0 || preamp_active) {
            1.0
        } else {
            0.0
        };
        if self.wet < target_wet {
            self.wet = (self.wet + self.wet_step).min(target_wet);
        } else if self.wet > target_wet {
            self.wet = (self.wet - self.wet_step).max(target_wet);
        }
        if (self.target_preamp_gain - self.preamp_gain).abs() > 1e-5 {
            self.preamp_gain = self.preamp_coeff * self.preamp_gain
                + (1.0 - self.preamp_coeff) * self.target_preamp_gain;
        } else {
            self.preamp_gain = self.target_preamp_gain;
        }
        if self.wet > 0.0 {
            let len = frame.len().min(MAX_DSP_CHANNELS);
            self.dry_scratch[..len].copy_from_slice(&frame[..len]);
            for (ch, sample) in frame[..len].iter_mut().enumerate() {
                let mut value = *sample * self.preamp_gain;
                for band in &mut self.bands[..self.band_count] {
                    value = band.process(ch, value);
                }
                *sample = self.dry_scratch[ch] + self.wet * (value - self.dry_scratch[ch]);
            }
        }
        self.limiter.process_frame(frame);
    }
}

/// Optional 3-band transition EQ envelope (70Hz low shelf, 1kHz peak dip, 13kHz high shelf).
pub(super) struct TransitionEq {
    active: bool,
    incoming: bool,
    sample_rate: u32,
    envelope: TransitionEqEnvelope,
    last_step: usize,
    low: [DirectForm1<f32>; MAX_DSP_CHANNELS],
    mid: [DirectForm1<f32>; MAX_DSP_CHANNELS],
    high: [DirectForm1<f32>; MAX_DSP_CHANNELS],
}

impl TransitionEq {
    pub fn inactive(sample_rate: u32) -> Self {
        let rate = sample_rate.max(8_000) as f32;
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let unity = |freq: f32, kind: Type<f32>| {
            let clamped = freq.min(rate * 0.45);
            Coefficients::<f32>::from_params(kind, rate.hz(), clamped.hz(), q)
                .expect("transition EQ coefficients are valid")
        };
        Self {
            active: false,
            incoming: false,
            sample_rate: sample_rate.max(8_000),
            envelope: TransitionEqEnvelope {
                low_cut_db: 0.0,
                mid_cut_db: 0.0,
                high_cut_db: 0.0,
            },
            last_step: usize::MAX,
            low: [DirectForm1::new(unity(70.0, Type::LowShelf(0.0))); MAX_DSP_CHANNELS],
            mid: [DirectForm1::new(unity(1000.0, Type::PeakingEQ(0.0))); MAX_DSP_CHANNELS],
            high: [DirectForm1::new(unity(13000.0, Type::HighShelf(0.0))); MAX_DSP_CHANNELS],
        }
    }

    pub fn arm(
        &mut self,
        sample_rate: u32,
        incoming: bool,
        envelope: Option<TransitionEqEnvelope>,
    ) {
        self.sample_rate = sample_rate.max(8_000);
        self.incoming = incoming;
        self.last_step = usize::MAX;
        if let Some(env) = envelope {
            self.active = env.low_cut_db > 0.01 || env.mid_cut_db > 0.01 || env.high_cut_db > 0.01;
            self.envelope = env;
            for ch in 0..MAX_DSP_CHANNELS {
                self.low[ch].reset_state();
                self.mid[ch].reset_state();
                self.high[ch].reset_state();
            }
        } else {
            self.active = false;
        }
    }

    pub fn clear(&mut self) {
        self.active = false;
        self.last_step = usize::MAX;
    }

    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32], progress: f32) {
        if !self.active {
            return;
        }
        const STEPS: usize = 48;
        let p = progress.clamp(0.0, 1.0);
        let step = ((p * (STEPS - 1) as f32).round() as usize).min(STEPS - 1);
        if step != self.last_step {
            self.last_step = step;
            let t = step as f32 / (STEPS - 1) as f32;
            let s = 0.5 - 0.5 * (std::f32::consts::PI * t).cos();
            let cut = if self.incoming {
                0.95 * (1.0 - s)
            } else {
                0.05 + 0.95 * s
            };
            let mid_cut = (std::f32::consts::PI * t).sin();
            let q = std::f32::consts::FRAC_1_SQRT_2;
            let rate = self.sample_rate as f32;
            if let Ok(c) = Coefficients::<f32>::from_params(
                Type::LowShelf(-self.envelope.low_cut_db * cut),
                rate.hz(),
                70.0_f32.hz(),
                q,
            ) {
                for f in &mut self.low {
                    f.update_coefficients(c);
                }
            }
            if let Ok(c) = Coefficients::<f32>::from_params(
                Type::PeakingEQ(-self.envelope.mid_cut_db * mid_cut),
                rate.hz(),
                1000.0_f32.hz(),
                q,
            ) {
                for f in &mut self.mid {
                    f.update_coefficients(c);
                }
            }
            if let Ok(c) = Coefficients::<f32>::from_params(
                Type::HighShelf(-self.envelope.high_cut_db * cut),
                rate.hz(),
                13000.0_f32.min(rate * 0.45).hz(),
                q,
            ) {
                for f in &mut self.high {
                    f.update_coefficients(c);
                }
            }
        }
        let len = frame.len().min(MAX_DSP_CHANNELS);
        for (ch, sample) in frame[..len].iter_mut().enumerate() {
            let y = self.low[ch].run(*sample);
            let y = self.mid[ch].run(y);
            *sample = self.high[ch].run(y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_curves_preserve_endpoints_and_equal_power() {
        for curve in [
            CrossfadeCurve::Linear,
            CrossfadeCurve::EqualPower,
            CrossfadeCurve::SCurve,
        ] {
            let (out0, in0) = curve.gains(0.0);
            let (out1, in1) = curve.gains(1.0);
            assert!((out0 - 1.0).abs() < 1e-5);
            assert!(in0.abs() < 1e-5);
            assert!(out1.abs() < 1e-5);
            assert!((in1 - 1.0).abs() < 1e-5);
        }
        let (out_mid, in_mid) = CrossfadeCurve::EqualPower.gains(0.5);
        assert!((out_mid * out_mid + in_mid * in_mid - 1.0).abs() < 1e-5);
    }

    #[test]
    fn loudness_gain_respects_mode_target_and_clipping_guard() {
        let off = LoudnessOptions::default();
        assert_eq!(
            compute_loudness_gain(off, Some(-20.0), Some(-2.0), None, None, None),
            1.0
        );
        let on = LoudnessOptions {
            mode: LoudnessMode::Track,
            target_lufs: -14.0,
            preamp_db: 0.0,
            prevent_clipping: true,
        };
        // Measured -20 LUFS with -2 dBTP -> wants +6 dB, clamped to +2 dB by true peak guard.
        let gain = compute_loudness_gain(on, Some(-20.0), Some(-2.0), None, None, None);
        assert!((gain - db_to_linear(2.0)).abs() < 1e-3);

        let no_guard = LoudnessOptions {
            prevent_clipping: false,
            ..on
        };
        let boosted = compute_loudness_gain(no_guard, Some(-20.0), Some(-2.0), None, None, None);
        assert!((boosted - db_to_linear(6.0)).abs() < 1e-3);

        // Provider gain relative to explicit -23 LUFS reference targeting -14 LUFS: -5 + (-14 - -23) = +4 dB.
        let ref_gain = compute_loudness_gain(no_guard, None, None, Some(-5.0), Some(-23.0), None);
        assert!((ref_gain - db_to_linear(4.0)).abs() < 1e-3);
    }

    #[test]
    fn master_dsp_and_limiter_bound_peaks_and_validate_limits() {
        let mut opts = AudioDspOptions {
            enabled: true,
            preamp_db: 0.0,
            bands: vec![FilterBand {
                enabled: true,
                kind: FilterKind::LowPass,
                freq_hz: 1000.0,
                q: 0.707,
                gain_db: 0.0,
            }],
            limiter_enabled: true,
            limiter_ceiling_db: -1.0,
            loudness: LoudnessOptions::default(),
        };
        assert!(opts.validate().is_ok());
        opts.preamp_db = MAX_PREAMP_DB + 1.0;
        assert!(opts.validate().is_err());
        opts.preamp_db = 0.0;
        opts.bands = vec![FilterBand::default(); MAX_DSP_BANDS + 1];
        assert!(opts.validate().is_err());

        let mut chain = MasterDspChain::new(48_000);
        chain.apply_snapshot(&DspSnapshot::from_options(&AudioDspOptions {
            enabled: true,
            preamp_db: 0.0,
            bands: vec![FilterBand {
                enabled: true,
                kind: FilterKind::Peak,
                freq_hz: 1000.0,
                q: 1.0,
                gain_db: 12.0,
            }],
            limiter_enabled: true,
            limiter_ceiling_db: -0.5,
            loudness: LoudnessOptions::default(),
        }));
        let mut frame = [2.5_f32, -2.5_f32];
        chain.process_frame(&mut frame);
        assert!(frame[0].abs() <= 1.0 && frame[1].abs() <= 1.0);
    }

    #[test]
    fn preamp_applies_without_bands_and_deserializes_legacy_json() {
        let legacy: AudioDspOptions = serde_json::from_str(
            r#"{"enabled":true,"bands":[],"limiterEnabled":true,"limiterCeilingDb":-0.5}"#,
        )
        .expect("legacy dsp json without preampDb should deserialize");
        assert_eq!(legacy.preamp_db, 0.0);

        let mut chain = MasterDspChain::new(48_000);
        chain.apply_snapshot(&DspSnapshot::from_options(&AudioDspOptions {
            enabled: true,
            preamp_db: -6.0,
            bands: Vec::new(),
            limiter_enabled: false,
            limiter_ceiling_db: 0.0,
            loudness: LoudnessOptions::default(),
        }));
        let mut frame = [0.5_f32, -0.5_f32];
        for _ in 0..1000 {
            frame = [0.5, -0.5];
            chain.process_frame(&mut frame);
        }
        let expected = 0.5 * db_to_linear(-6.0);
        assert!((frame[0] - expected).abs() < 1e-3);
        assert!((frame[1] + expected).abs() < 1e-3);
    }

    #[test]
    fn transition_plan_validates_bounds() {
        let valid = TransitionPlan {
            queue_revision: 3,
            current_key: "a".into(),
            next_key: "b".into(),
            target_ms: 150_000,
            cue_ms: 2_000,
            overlap_ms: 4_000,
            curve: CrossfadeCurve::SCurve,
            out_gain_db: -1.0,
            in_gain_db: 0.5,
            out_eq: Some(TransitionEqEnvelope {
                low_cut_db: 20.0,
                mid_cut_db: 6.0,
                high_cut_db: 12.0,
            }),
            in_eq: None,
        };
        assert!(valid.validate().is_ok());
        let mut invalid = valid.clone();
        invalid.overlap_ms = u64::from(MAX_CROSSFADE_MS) + 1;
        assert!(invalid.validate().is_err());
    }
}
