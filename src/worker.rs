// SPDX-License-Identifier: MIT
//! (Turbo, feature `threads`, a PROTOTYPE.) The PPU's pending work on another
//! core: between sync points the CPU thread publishes how far the PPU may run, a
//! worker runs it there, and the CPU thread joins (waits until the worker has
//! reached the published target) before it touches the PPU itself
//! (docs/multicore-design.md).
//!
//! The protocol: the worker only ever runs the PPU to a published target, and a
//! target is never at or past the board's `ppu_due` (so the worker never applies
//! a delayed register effect, never changes the NMI output or the frame count:
//! those happen on the CPU thread, joined). The CPU thread touches the PPU only
//! between a join and its next publish. Times are 32-bit offsets from a base fixed
//! while the worker is idle (the 3DS has no 64-bit atomics).
//!
//! SOUNDNESS, NOT YET MET: the cartridge lives inside the PPU (`ppu.cart`), and the
//! CPU thread uses it (PRG RAM, every write's `cpu_write`) while the worker holds
//! the PPU through `&mut Ppu` in `run_to`. The worker never reads `cart` (its
//! fetches go through the CHR view), so no memory is shared between them, but
//! Rust's aliasing rules still forbid the overlapping references. The fix is the
//! cartridge out of the PPU; until it is made, this stays behind the feature,
//! off by default, for measuring only.

use crate::ppu::Ppu;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

const IDLE: u32 = 0;
const ACTIVE: u32 = 1;
const QUIT: u32 = 2;

struct Shared {
    state: AtomicU32,
    /// Counts runs: the worker resets its progress and base when it changes, so a
    /// run that starts before it saw the last one end is not mistaken for it.
    epoch: AtomicU32,
    ppu: AtomicPtr<Ppu>,
    /// The base time of the offsets, written only while the worker is idle.
    base: std::sync::Mutex<i64>,
    target: AtomicU32,
    done: AtomicU32,
}

pub struct PpuWorker {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
    base: i64,
    published: u32,
}

impl PpuWorker {
    pub fn new() -> PpuWorker {
        let shared = Arc::new(Shared {
            state: AtomicU32::new(IDLE),
            epoch: AtomicU32::new(0),
            ppu: AtomicPtr::new(std::ptr::null_mut()),
            base: std::sync::Mutex::new(0),
            target: AtomicU32::new(0),
            done: AtomicU32::new(0),
        });
        let worker = shared.clone();
        let handle = std::thread::Builder::new()
            .name("ppu".into())
            .spawn(move || run(worker))
            .expect("the PPU worker thread");
        PpuWorker {
            shared,
            handle: Some(handle),
            base: 0,
            published: 0,
        }
    }

    /// Start a run: the worker may run `ppu` from now on, to published targets.
    /// The PPU must not move until [`PpuWorker::stop`].
    pub fn start(&mut self, ppu: &mut Ppu) {
        self.base = ppu.time;
        *self.shared.base.lock().unwrap() = self.base;
        self.published = 0;
        self.shared.target.store(0, Ordering::Relaxed);
        self.shared.done.store(0, Ordering::Relaxed);
        self.shared.ppu.store(ppu as *mut Ppu, Ordering::Relaxed);
        self.shared.epoch.fetch_add(1, Ordering::Release);
        self.shared.state.store(ACTIVE, Ordering::Release);
        if let Some(handle) = &self.handle {
            handle.thread().unpark();
        }
    }

    /// Let the worker run the PPU to `time` (no later than the CPU's own time and
    /// before the board's `ppu_due`).
    #[inline(always)]
    pub fn publish(&mut self, time: i64) {
        // The base is the PPU's time at the start, which may be a little past the
        // CPU's: nothing to publish until the CPU is past it.
        if time <= self.base {
            return;
        }
        let offset = (time - self.base) as u32;
        if offset > self.published {
            self.published = offset;
            self.shared.target.store(offset, Ordering::Release);
        }
    }

    /// Wait until the worker has run the PPU to the last published target; the
    /// caller may then touch the PPU until it publishes again.
    #[inline(always)]
    pub fn join(&self) {
        let target = self.published;
        while self.shared.done.load(Ordering::Acquire) < target {
            std::hint::spin_loop();
        }
    }

    /// End a run: joined, and the worker idle (parked).
    pub fn stop(&mut self) {
        self.join();
        self.shared.state.store(IDLE, Ordering::Release);
        self.shared
            .ppu
            .store(std::ptr::null_mut(), Ordering::Relaxed);
    }
}

impl Default for PpuWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PpuWorker {
    fn drop(&mut self) {
        self.shared.state.store(QUIT, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

fn run(shared: Arc<Shared>) {
    let mut done = 0u32;
    let mut base = 0i64;
    let mut epoch = 0u32;
    loop {
        match shared.state.load(Ordering::Acquire) {
            QUIT => return,
            ACTIVE => {
                let now = shared.epoch.load(Ordering::Acquire);
                if now != epoch {
                    epoch = now;
                    done = 0;
                    base = *shared.base.lock().unwrap();
                }
                let target = shared.target.load(Ordering::Acquire);
                if target > done {
                    let ppu = shared.ppu.load(Ordering::Relaxed);
                    // SAFETY (see the module's note): the CPU thread does not touch
                    // the PPU between its publish and its join, and the target is
                    // before every time the CPU thread must handle itself.
                    unsafe { (*ppu).run_to(base + target as i64) };
                    done = target;
                    shared.done.store(done, Ordering::Release);
                } else {
                    std::hint::spin_loop();
                }
            }
            _ => std::thread::park(),
        }
    }
}
