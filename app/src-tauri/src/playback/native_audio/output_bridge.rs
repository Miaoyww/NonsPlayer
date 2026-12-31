//! Decouples the `Mixer` internal bus format `(bus_rate, bus_channels)` from the active
//! physical audio output format `(out_rate, out_channels)`.
//!
//! - `RenderWorker` runs on a dedicated lightweight OS thread (`nons-audio-render`), owns
//!   `Mixer`, and converts bus `f32` PCM to the device format using FFmpeg's `SwrContext`
//!   only when the output format differs from the bus format (zero-cost bypass when equal).
//! - `OutputPipe` holds a strictly bounded SPSC ring buffer (~40 ms) shared between the
//!   render thread and whichever output stream (CPAL shared or WASAPI exclusive) is active.
//! - Switching devices or sample rates / channel counts only calls `pipe.set_format(...)`
//!   and rebuilds the thin output stream. Decoders, HTTP streams, `ResourceTicket` leases,
//!   buffered PCM, preloaded next tracks, and transition plans remain untouched.

use super::mixer::{Mixer, RtState};
use crate::model::AppResult;
use crossbeam_queue::ArrayQueue;
use ffmpeg_audio::{sys, FfErrorExt as _};
use std::{
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, OnceLock,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const MAX_CHANNELS: usize = 32;
const BUS_RENDER_FRAMES: usize = 256;
const OUT_RING_MS: usize = 40;
const OUT_CHUNK_FRAMES: usize = 256;
const MAX_RING_CHUNKS: usize = 64;
const ACTIVE_PARK_TIMEOUT: Duration = Duration::from_millis(2);
const IDLE_PARK_TIMEOUT: Duration = Duration::from_millis(10);

fn pack_format(rate: u32, channels: usize) -> u64 {
    (u64::from(rate) << 32) | (channels as u64 & 0xFFFF_FFFF)
}

fn unpack_format(packed: u64) -> (u32, usize) {
    let rate = (packed >> 32) as u32;
    let channels = (packed & 0xFFFF_FFFF) as usize;
    (rate.max(8_000), channels.clamp(1, MAX_CHANNELS))
}

fn compute_target_chunks(rate: u32) -> usize {
    (rate as usize * OUT_RING_MS / 1000)
        .div_ceil(OUT_CHUNK_FRAMES)
        .clamp(2, MAX_RING_CHUNKS)
}

fn update_ring_latency(pipe: &OutputPipe, frames: u64) {
    let (out_rate, _) = unpack_format(pipe.target_format.load(Ordering::Acquire));
    let ms = frames.saturating_mul(1000) / u64::from(out_rate.max(1));
    pipe.rt.output_ring_ms.store(ms, Ordering::Release);
}

struct OutChunk {
    format_epoch: u64,
    content_epoch: u64,
    rate: u32,
    channels: usize,
    samples: Vec<f32>,
}

impl OutChunk {
    const fn empty() -> Self {
        Self {
            format_epoch: 0,
            content_epoch: 0,
            rate: 0,
            channels: 0,
            samples: Vec::new(),
        }
    }

    fn frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels
        }
    }
}

/// Lock-free SPSC bridge between `RenderWorker` and the active output stream callback.
pub(super) struct OutputPipe {
    queue: ArrayQueue<OutChunk>,
    recycled: ArrayQueue<OutChunk>,
    bus_rate: u32,
    bus_channels: usize,
    target_format: AtomicU64,
    format_epoch: AtomicU64,
    content_epoch: AtomicU64,
    ring_frames: AtomicU64,
    target_chunks: AtomicUsize,
    stop: AtomicBool,
    producer_waiting: AtomicBool,
    producer_thread: OnceLock<thread::Thread>,
    pub rt: Arc<RtState>,
}

impl OutputPipe {
    fn new(
        bus_rate: u32,
        bus_channels: usize,
        out_rate: u32,
        out_channels: usize,
        rt: Arc<RtState>,
    ) -> Arc<Self> {
        let out_rate = out_rate.max(8_000);
        let out_channels = out_channels.clamp(1, MAX_CHANNELS);
        let target_chunks = compute_target_chunks(out_rate);
        let recycled = ArrayQueue::new(MAX_RING_CHUNKS + 2);
        let initial_cap = OUT_CHUNK_FRAMES * out_channels;
        for _ in 0..target_chunks + 2 {
            let _ = recycled.push(OutChunk {
                format_epoch: 0,
                content_epoch: 0,
                rate: out_rate,
                channels: out_channels,
                samples: Vec::with_capacity(initial_cap),
            });
        }
        rt.output_ring_ms.store(0, Ordering::Release);
        Arc::new(Self {
            queue: ArrayQueue::new(MAX_RING_CHUNKS),
            recycled,
            bus_rate: bus_rate.max(8_000),
            bus_channels: bus_channels.clamp(1, MAX_CHANNELS),
            target_format: AtomicU64::new(pack_format(out_rate, out_channels)),
            format_epoch: AtomicU64::new(0),
            content_epoch: AtomicU64::new(0),
            ring_frames: AtomicU64::new(0),
            target_chunks: AtomicUsize::new(target_chunks),
            stop: AtomicBool::new(false),
            producer_waiting: AtomicBool::new(false),
            producer_thread: OnceLock::new(),
            rt,
        })
    }

    pub fn bus_format(&self) -> (u32, usize) {
        (self.bus_rate, self.bus_channels)
    }

    pub fn target_format(&self) -> (u32, usize) {
        unpack_format(self.target_format.load(Ordering::Acquire))
    }

    /// Switches the device-side format without touching `Decoder`, `Buffer`, or `Mixer`.
    /// Callers MUST drop the previous output stream first so only one consumer exists.
    pub fn set_format(&self, out_rate: u32, out_channels: usize) {
        let out_rate = out_rate.max(8_000);
        let out_channels = out_channels.clamp(1, MAX_CHANNELS);
        self.target_format
            .store(pack_format(out_rate, out_channels), Ordering::Release);
        self.target_chunks
            .store(compute_target_chunks(out_rate), Ordering::Release);
        self.format_epoch.fetch_add(1, Ordering::AcqRel);
        self.drain_queue();
        self.unpark_producer();
    }

    /// Flushes stale PCM after an in-place seek while keeping the active output stream alive.
    pub fn notify_seek(&self) {
        self.content_epoch.fetch_add(1, Ordering::AcqRel);
        self.drain_queue();
        self.unpark_producer();
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.unpark_producer();
    }

    pub fn consumer(self: &Arc<Self>, rate: u32, channels: usize) -> OutputConsumer {
        OutputConsumer {
            pipe: Arc::clone(self),
            expected_format_epoch: self.format_epoch.load(Ordering::Acquire),
            content_epoch: self.content_epoch.load(Ordering::Acquire),
            rate: rate.max(8_000),
            channels: channels.clamp(1, MAX_CHANNELS),
            current: OutChunk::empty(),
            offset: 0,
        }
    }

    fn drain_queue(&self) {
        while let Some(chunk) = self.queue.pop() {
            self.recycle(chunk);
        }
        self.ring_frames.store(0, Ordering::Release);
        self.rt.output_ring_ms.store(0, Ordering::Release);
    }

    fn add_frames(&self, frames: u64) {
        let total = self.ring_frames.fetch_add(frames, Ordering::Relaxed) + frames;
        update_ring_latency(self, total);
    }

    fn sub_frames(&self, frames: u64) {
        let prev = self
            .ring_frames
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                Some(current.saturating_sub(frames))
            })
            .unwrap_or(0);
        update_ring_latency(self, prev.saturating_sub(frames));
    }

    fn take_chunk(&self, capacity: usize) -> OutChunk {
        if let Some(mut chunk) = self.recycled.pop() {
            chunk.samples.clear();
            if chunk.samples.capacity() < capacity {
                chunk.samples.reserve(capacity - chunk.samples.capacity());
            }
            chunk
        } else {
            OutChunk {
                format_epoch: 0,
                content_epoch: 0,
                rate: 0,
                channels: 0,
                samples: Vec::with_capacity(capacity),
            }
        }
    }

    fn recycle(&self, mut chunk: OutChunk) {
        if chunk.samples.capacity() == 0 {
            return;
        }
        chunk.samples.clear();
        let _ = self.recycled.push(chunk);
    }

    fn unpark_producer(&self) {
        if let Some(thread) = self.producer_thread.get() {
            thread.unpark();
        }
    }
}

/// Thin lock-free, allocation-free, panic-free consumer owned by a CPAL or WASAPI stream.
pub(super) struct OutputConsumer {
    pipe: Arc<OutputPipe>,
    expected_format_epoch: u64,
    content_epoch: u64,
    rate: u32,
    channels: usize,
    current: OutChunk,
    offset: usize,
}

impl OutputConsumer {
    pub fn render_typed<T: cpal::Sample + cpal::FromSample<f32>>(&mut self, data: &mut [T]) {
        let channels = self.channels;
        if channels == 0 || channels > MAX_CHANNELS {
            data.fill(T::EQUILIBRIUM);
            return;
        }
        let mut consumed_frames = 0u64;
        let active_content_epoch = self.pipe.content_epoch.load(Ordering::Acquire);
        if active_content_epoch != self.content_epoch {
            self.offset = self.current.samples.len();
            self.content_epoch = active_content_epoch;
        }
        for frame in data.chunks_exact_mut(channels) {
            if self.ensure_frame(active_content_epoch) {
                let end = self.offset + channels;
                for (dst, src) in frame
                    .iter_mut()
                    .zip(&self.current.samples[self.offset..end])
                {
                    *dst = T::from_sample(src.clamp(-1.0, 1.0));
                }
                self.offset = end;
                consumed_frames += 1;
            } else {
                frame.fill(T::EQUILIBRIUM);
            }
        }
        let tail = data.len() / channels * channels;
        data[tail..].fill(T::EQUILIBRIUM);
        if consumed_frames > 0 {
            self.pipe.sub_frames(consumed_frames);
        }
        if self.pipe.producer_waiting.load(Ordering::Acquire) {
            self.pipe.unpark_producer();
        }
    }

    #[cfg(windows)]
    pub fn render_f32(&mut self, data: &mut [f32]) {
        let channels = self.channels;
        if channels == 0 || channels > MAX_CHANNELS {
            data.fill(0.0);
            return;
        }
        let mut consumed_frames = 0u64;
        let active_content_epoch = self.pipe.content_epoch.load(Ordering::Acquire);
        if active_content_epoch != self.content_epoch {
            self.offset = self.current.samples.len();
            self.content_epoch = active_content_epoch;
        }
        for frame in data.chunks_exact_mut(channels) {
            if self.ensure_frame(active_content_epoch) {
                let end = self.offset + channels;
                frame.copy_from_slice(&self.current.samples[self.offset..end]);
                self.offset = end;
                consumed_frames += 1;
            } else {
                frame.fill(0.0);
            }
        }
        let tail = data.len() / channels * channels;
        data[tail..].fill(0.0);
        if consumed_frames > 0 {
            self.pipe.sub_frames(consumed_frames);
        }
        if self.pipe.producer_waiting.load(Ordering::Acquire) {
            self.pipe.unpark_producer();
        }
    }

    fn ensure_frame(&mut self, active_content_epoch: u64) -> bool {
        if self.offset < self.current.samples.len()
            && self.current.format_epoch == self.expected_format_epoch
            && self.current.content_epoch == active_content_epoch
            && self.current.rate == self.rate
            && self.current.channels == self.channels
            && self.offset + self.channels <= self.current.samples.len()
        {
            return true;
        }
        loop {
            let Some(next) = self.pipe.queue.pop() else {
                self.offset = self.current.samples.len();
                return false;
            };
            let prev = std::mem::replace(&mut self.current, next);
            self.pipe.recycle(prev);
            if self.current.format_epoch != self.expected_format_epoch
                || self.current.content_epoch != active_content_epoch
                || self.current.rate != self.rate
                || self.current.channels != self.channels
                || self.current.samples.len() < self.channels
            {
                continue;
            }
            self.offset = 0;
            return true;
        }
    }
}

impl Drop for OutputConsumer {
    fn drop(&mut self) {
        let current = std::mem::replace(&mut self.current, OutChunk::empty());
        self.pipe.recycle(current);
    }
}

/// Control-plane handle owning the `nons-audio-render` thread for the active session.
pub(super) struct OutputBridge {
    pipe: Arc<OutputPipe>,
    thread: Option<JoinHandle<()>>,
}

impl OutputBridge {
    pub fn start(
        mixer: Mixer,
        bus_rate: u32,
        bus_channels: usize,
        out_rate: u32,
        out_channels: usize,
    ) -> AppResult<Self> {
        let rt = mixer.rt.clone();
        let pipe = OutputPipe::new(bus_rate, bus_channels, out_rate, out_channels, rt);
        let worker_pipe = Arc::clone(&pipe);
        let thread = thread::Builder::new()
            .name("nons-audio-render".into())
            .spawn(move || run_render_worker(mixer, worker_pipe))
            .map_err(|error| format!("启动音频渲染线程失败：{error}"))?;
        Ok(Self {
            pipe,
            thread: Some(thread),
        })
    }

    pub fn pipe(&self) -> Arc<OutputPipe> {
        Arc::clone(&self.pipe)
    }

    pub fn shutdown(&mut self) {
        self.pipe.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for OutputBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct OutputResampler {
    ctx: *mut sys::SwrContext,
    in_channels: usize,
    out_rate: u32,
    out_channels: usize,
    scratch: Vec<f32>,
}

// SAFETY: `SwrContext` is uniquely owned by `OutputResampler` and only used on one thread.
unsafe impl Send for OutputResampler {}

impl Drop for OutputResampler {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            unsafe {
                sys::swr_free(&raw mut self.ctx);
            }
        }
    }
}

impl OutputResampler {
    fn new(
        in_rate: u32,
        in_channels: usize,
        out_rate: u32,
        out_channels: usize,
    ) -> AppResult<Self> {
        let mut in_layout = unsafe { std::mem::zeroed::<sys::AVChannelLayout>() };
        let mut out_layout = unsafe { std::mem::zeroed::<sys::AVChannelLayout>() };
        unsafe {
            sys::av_channel_layout_default(&raw mut in_layout, in_channels as i32);
            sys::av_channel_layout_default(&raw mut out_layout, out_channels as i32);
        }
        let mut ctx = ptr::null_mut();
        let alloc_res = unsafe {
            sys::swr_alloc_set_opts2(
                &raw mut ctx,
                &raw const out_layout,
                sys::AVSampleFormat_AV_SAMPLE_FMT_FLT,
                out_rate as i32,
                &raw const in_layout,
                sys::AVSampleFormat_AV_SAMPLE_FMT_FLT,
                in_rate as i32,
                0,
                ptr::null_mut(),
            )
            .into_ff_result()
        };
        unsafe {
            sys::av_channel_layout_uninit(&raw mut in_layout);
            sys::av_channel_layout_uninit(&raw mut out_layout);
        }
        alloc_res.map_err(|error| format!("初始化输出重采样器失败：{error}"))?;
        if ctx.is_null() {
            return Err("初始化输出重采样器失败：内存不足".into());
        }
        if let Err(error) = unsafe { sys::swr_init(ctx).into_ff_result() } {
            unsafe {
                sys::swr_free(&raw mut ctx);
            }
            return Err(format!("初始化输出重采样器失败：{error}"));
        }
        let approx_out = (BUS_RENDER_FRAMES as u64)
            .saturating_mul(u64::from(out_rate))
            .div_ceil(u64::from(in_rate.max(1))) as usize
            + 64;
        Ok(Self {
            ctx,
            in_channels,
            out_rate,
            out_channels,
            scratch: vec![0.0_f32; approx_out * out_channels],
        })
    }

    fn flush(&mut self) {
        if let Err(error) = unsafe { sys::swr_init(self.ctx).into_ff_result() } {
            crate::infrastructure::diagnostics::warn("playback.output_resampler.flush", error);
        }
    }

    fn convert(&mut self, input: &[f32]) -> AppResult<&[f32]> {
        let in_frames = input.len() / self.in_channels;
        if in_frames == 0 {
            return Ok(&[]);
        }
        let expected_frames = unsafe { sys::swr_get_out_samples(self.ctx, in_frames as i32) }
            .into_ff_result()
            .map_err(|error| format!("计算输出重采样长度失败：{error}"))?;
        if expected_frames <= 0 {
            return Ok(&[]);
        }
        let needed_samples = expected_frames as usize * self.out_channels;
        if self.scratch.len() < needed_samples {
            self.scratch.resize(needed_samples, 0.0);
        }
        let in_ptr = input.as_ptr().cast::<u8>();
        let in_ptrs = [in_ptr];
        let mut out_ptrs = [self.scratch.as_mut_ptr().cast::<u8>()];
        let actual_frames = unsafe {
            sys::swr_convert(
                self.ctx,
                out_ptrs.as_mut_ptr(),
                expected_frames,
                in_ptrs.as_ptr(),
                in_frames as i32,
            )
        }
        .into_ff_result()
        .map_err(|error| format!("输出重采样失败：{error}"))?;
        Ok(&self.scratch[..actual_frames as usize * self.out_channels])
    }
}

fn push_samples(
    pipe: &OutputPipe,
    samples: &[f32],
    format_epoch: u64,
    content_epoch: u64,
    out_rate: u32,
    out_channels: usize,
) {
    let chunk_samples = OUT_CHUNK_FRAMES * out_channels;
    for slice in samples.chunks(chunk_samples) {
        if slice.is_empty() || slice.len() < out_channels {
            break;
        }
        let aligned_len = slice.len() / out_channels * out_channels;
        loop {
            if pipe.stop.load(Ordering::Acquire)
                || pipe.format_epoch.load(Ordering::Acquire) != format_epoch
                || pipe.content_epoch.load(Ordering::Acquire) != content_epoch
            {
                return;
            }
            if pipe.queue.len() < pipe.target_chunks.load(Ordering::Acquire) {
                let mut chunk = pipe.take_chunk(chunk_samples);
                chunk.format_epoch = format_epoch;
                chunk.content_epoch = content_epoch;
                chunk.rate = out_rate;
                chunk.channels = out_channels;
                chunk.samples.extend_from_slice(&slice[..aligned_len]);
                let frames = chunk.frames() as u64;
                if pipe.queue.push(chunk).is_ok() {
                    if pipe.format_epoch.load(Ordering::Acquire) != format_epoch
                        || pipe.content_epoch.load(Ordering::Acquire) != content_epoch
                    {
                        pipe.drain_queue();
                        return;
                    }
                    pipe.add_frames(frames);
                    break;
                }
            }
            pipe.producer_waiting.store(true, Ordering::Release);
            if pipe.queue.len() < pipe.target_chunks.load(Ordering::Acquire)
                || pipe.stop.load(Ordering::Acquire)
                || pipe.format_epoch.load(Ordering::Acquire) != format_epoch
                || pipe.content_epoch.load(Ordering::Acquire) != content_epoch
            {
                pipe.producer_waiting.store(false, Ordering::Release);
                continue;
            }
            thread::park_timeout(ACTIVE_PARK_TIMEOUT);
            pipe.producer_waiting.store(false, Ordering::Release);
        }
    }
}

fn run_render_worker(mut mixer: Mixer, pipe: Arc<OutputPipe>) {
    let _ = pipe.producer_thread.set(thread::current());
    let (bus_rate, bus_channels) = pipe.bus_format();
    let mut bus_buf = vec![0.0_f32; BUS_RENDER_FRAMES * bus_channels];
    let mut active_format_epoch = u64::MAX;
    let mut active_content_epoch = pipe.content_epoch.load(Ordering::Acquire);
    let mut active_rate = bus_rate;
    let mut active_channels = bus_channels;
    let mut resampler: Option<OutputResampler> = None;

    while !pipe.stop.load(Ordering::Acquire) {
        let format_epoch = pipe.format_epoch.load(Ordering::Acquire);
        if format_epoch != active_format_epoch {
            let (out_rate, out_channels) = pipe.target_format();
            active_format_epoch = format_epoch;
            active_rate = out_rate;
            active_channels = out_channels;
            resampler = if out_rate == bus_rate && out_channels == bus_channels {
                None
            } else {
                match OutputResampler::new(bus_rate, bus_channels, out_rate, out_channels) {
                    Ok(r) => {
                        log::info!(
                            target: "nons::audio",
                            "operation=playback.output_resampler stage=configured bus_rate={bus_rate} bus_ch={bus_channels} out_rate={out_rate} out_ch={out_channels}"
                        );
                        Some(r)
                    }
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "playback.output_resampler.init",
                            error,
                        );
                        None
                    }
                }
            };
        }

        let content_epoch = pipe.content_epoch.load(Ordering::Acquire);
        if content_epoch != active_content_epoch {
            active_content_epoch = content_epoch;
            if let Some(r) = resampler.as_mut() {
                r.flush();
            }
        }

        mixer.apply_pending();
        let playing = mixer.rt.playing.load(Ordering::Acquire);
        let silent = mixer.rt.envelope_silent.load(Ordering::Acquire);
        if !playing && silent {
            mixer.publish_telemetry();
            pipe.producer_waiting.store(true, Ordering::Release);
            if !pipe.stop.load(Ordering::Acquire)
                && !mixer.rt.playing.load(Ordering::Acquire)
                && pipe.format_epoch.load(Ordering::Acquire) == active_format_epoch
                && pipe.content_epoch.load(Ordering::Acquire) == active_content_epoch
                && mixer.rt.commands.is_empty()
            {
                thread::park_timeout(IDLE_PARK_TIMEOUT);
            }
            pipe.producer_waiting.store(false, Ordering::Release);
            continue;
        }

        let target_chunks = pipe.target_chunks.load(Ordering::Acquire);
        if pipe.queue.len() >= target_chunks {
            pipe.producer_waiting.store(true, Ordering::Release);
            if pipe.queue.len() >= target_chunks
                && !pipe.stop.load(Ordering::Acquire)
                && pipe.format_epoch.load(Ordering::Acquire) == active_format_epoch
                && pipe.content_epoch.load(Ordering::Acquire) == active_content_epoch
            {
                thread::park_timeout(ACTIVE_PARK_TIMEOUT);
            }
            pipe.producer_waiting.store(false, Ordering::Release);
            continue;
        }

        // Wait until the resampler matches the target format before pushing if init failed.
        if resampler.is_none() && (active_rate != bus_rate || active_channels != bus_channels) {
            thread::park_timeout(IDLE_PARK_TIMEOUT);
            continue;
        }

        mixer.render(&mut bus_buf);
        if let Some(r) = resampler.as_mut() {
            let out_rate = r.out_rate;
            let out_channels = r.out_channels;
            match r.convert(&bus_buf) {
                Ok(out) => {
                    if !out.is_empty() {
                        push_samples(
                            &pipe,
                            out,
                            active_format_epoch,
                            active_content_epoch,
                            out_rate,
                            out_channels,
                        );
                    }
                }
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "playback.output_resampler.convert",
                        error,
                    );
                }
            }
        } else {
            push_samples(
                &pipe,
                &bus_buf,
                active_format_epoch,
                active_content_epoch,
                bus_rate,
                bus_channels,
            );
        }
    }
    pipe.drain_queue();
}
