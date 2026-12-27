use crossbeam_queue::ArrayQueue;
use ffmpeg_audio::HttpCancelHandle;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Condvar, Mutex,
};

pub(super) const CHUNK_FRAMES: usize = 1024;
pub(super) const BUFFER_MS: usize = 2000;

/// Pre-allocated PCM chunk tagged with its seek epoch and source timestamp.
#[derive(Debug)]
pub(super) struct Chunk {
    pub epoch: u64,
    pub base_ms: u64,
    pub samples: Vec<f32>,
}

impl Chunk {
    pub(super) const fn empty() -> Self {
        Self {
            epoch: 0,
            base_ms: 0,
            samples: Vec::new(),
        }
    }
}

pub(super) struct Buffer {
    pub samples: ArrayQueue<Chunk>,
    recycled: ArrayQueue<Chunk>,
    pub stop: AtomicBool,
    pub done: AtomicBool,
    pub failed: AtomicBool,
    pub failure_retryable: AtomicBool,
    pub duration_ms: AtomicU64,
    /// Monotonically incremented on each in-place seek.
    pub seek_epoch: AtomicU64,
    /// Source timestamp (ms) requested by the latest seek.
    pub seek_target_ms: AtomicU64,
    /// Seek epoch the decoder has completed seeking to and is currently decoding/finished for.
    pub applied_epoch: AtomicU64,
    /// Error text written only by the decoder thread and read only by the control thread.
    pub error: Mutex<Option<String>>,
    /// Wakeup signal for a parked decoder waiting for either a seek or stop.
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
    pub cancel: HttpCancelHandle,
    pub rate: u32,
    pub channels: usize,
}

impl Buffer {
    pub fn new(rate: u32, channels: usize, duration_ms: u64, start_ms: u64) -> Arc<Self> {
        let capacity = (rate as usize * BUFFER_MS / 1000)
            .div_ceil(CHUNK_FRAMES)
            .max(2);
        let recycled = ArrayQueue::new(capacity + 2);
        for _ in 0..capacity + 2 {
            let _ = recycled.push(Chunk {
                epoch: 0,
                base_ms: start_ms,
                samples: Vec::with_capacity(CHUNK_FRAMES * channels),
            });
        }
        Arc::new(Self {
            samples: ArrayQueue::new(capacity),
            recycled,
            stop: AtomicBool::new(false),
            done: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            failure_retryable: AtomicBool::new(false),
            duration_ms: AtomicU64::new(duration_ms),
            seek_epoch: AtomicU64::new(0),
            seek_target_ms: AtomicU64::new(start_ms),
            applied_epoch: AtomicU64::new(0),
            error: Mutex::new(None),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            cancel: HttpCancelHandle::new(),
            rate,
            channels,
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.cancel.cancel();
        self.wake();
    }

    /// Requests an in-place seek to `target_ms` (source timeline) and returns the new epoch.
    pub fn request_seek(&self, target_ms: u64) -> u64 {
        self.seek_target_ms.store(target_ms, Ordering::Release);
        let epoch = self.seek_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.done.store(false, Ordering::Release);
        self.wake();
        epoch
    }

    /// Discards any buffered chunks whose epoch does not match `active_epoch`.
    pub fn drain_stale(&self, active_epoch: u64) {
        while let Some(chunk) = self.samples.pop() {
            if chunk.epoch == active_epoch {
                // Should not happen in SPSC producer usage, but keep safe by recycling.
                self.recycle(chunk);
            } else {
                self.recycle(chunk);
            }
        }
    }

    /// Parks the decoder thread after EOF until either a newer seek arrives or stop is set.
    /// Returns `true` if a newer seek epoch is pending.
    pub fn wait_for_seek_or_stop(&self, current_epoch: u64) -> bool {
        let Ok(mut guard) = self.wake_lock.lock() else {
            return false;
        };
        loop {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            if self.seek_epoch.load(Ordering::Acquire) != current_epoch {
                return true;
            }
            guard = match self.wake_cv.wait(guard) {
                Ok(next) => next,
                Err(_) => return false,
            };
        }
    }

    fn wake(&self) {
        if let Ok(_guard) = self.wake_lock.lock() {
            self.wake_cv.notify_all();
        }
    }

    pub fn fail(&self, error: String, retryable: bool) {
        if let Ok(mut slot) = self.error.lock() {
            *slot = Some(error);
        }
        self.failure_retryable.store(retryable, Ordering::Release);
        self.failed.store(true, Ordering::Release);
    }

    pub fn take_chunk(&self) -> Option<Chunk> {
        self.recycled.pop()
    }

    /// Lock-free and panic-free recycle safe to call from the CPAL real-time callback.
    pub fn recycle(&self, mut chunk: Chunk) {
        if chunk.samples.capacity() == 0 {
            return;
        }
        chunk.samples.clear();
        let _ = self.recycled.push(chunk);
    }
}
