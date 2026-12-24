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

use crate::apu::Apu;
use crate::ppu::Ppu;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

/// The worker is at rest: only the worker says so (from STOPPING), and only then
/// may the CPU thread begin another run.
const IDLE: u32 = 0;
const ACTIVE: u32 = 1;
const QUIT: u32 = 2;
/// The CPU thread has ended the run; the worker may still be on its last look
/// round it, holding values it read there.
const STOPPING: u32 = 3;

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
    /// (Turbo, the APU's quiet clocks.) The APU, and the clocks handed over and
    /// run since the run began: the worker runs them when the PPU has no target.
    apu: AtomicPtr<Apu>,
    apu_target: AtomicU32,
    apu_done: AtomicU32,
    /// The end of the clocks some side has claimed to run. A range is claimed by
    /// moving this from its start to its end (compare and swap), so each runs
    /// once; its claimant runs it only once `apu_done` reaches its start, so the
    /// clocks run in order, whichever side runs them.
    apu_claimed: AtomicU32,
    /// (Feature `wait-stats`, measuring only.) Microseconds the worker has spent
    /// running the PPU, over its whole life.
    #[cfg(feature = "wait-stats")]
    busy_us: AtomicU32,
    #[cfg(feature = "wait-stats")]
    visible_dots: AtomicU32,
}

/// (Feature `wait-stats`, measuring only.) Where the time of threaded runs went.
#[cfg(feature = "wait-stats")]
#[derive(Clone, Copy, Debug, Default)]
pub struct WaitStats {
    /// Microseconds the CPU thread spun in joins, waiting for the worker.
    pub cpu_wait_us: u64,
    /// Joins that had to wait at all.
    pub waits: u64,
    /// Joins in all.
    pub joins: u64,
    /// Microseconds the worker spent running the PPU.
    pub worker_busy_us: u64,
    /// Dots of visible lines (0-239) the worker ran; the rest of them the CPU
    /// thread ran itself (after joins, at events).
    pub worker_visible_dots: u64,
    /// By the board's join site (board.rs `ppu_join`'s argument): microseconds
    /// waited, and joins that waited.
    pub site_wait_us: [u64; SITES],
    pub site_waits: [u64; SITES],
    /// By site: master ticks the worker was behind the target when a wait began.
    pub site_lag_ticks: [u64; SITES],
}

/// (Feature `wait-stats`.) The board's join sites, by its numbering.
#[cfg(feature = "wait-stats")]
pub const SITES: usize = 10;
#[cfg(feature = "wait-stats")]
pub const SITE_NAMES: [&str; SITES] = [
    "event due",
    "pad strobe/oe",
    "PPU register write",
    "cartridge write",
    "PPU register read",
    "$4016/7 read",
    "DMA start",
    "DMA OAM write",
    "DMA $40xx read",
    "run end",
];

pub struct PpuWorker {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
    base: i64,
    published: u32,
    apu_published: u32,
    #[cfg(feature = "wait-stats")]
    stats: std::cell::Cell<WaitStats>,
    /// (wait-stats) The last join's wait, if it waited: ticks behind, microseconds.
    #[cfg(feature = "wait-stats")]
    pub last_wait: std::cell::Cell<(u64, u64)>,
}

/// The 3DS: `std::thread` cannot choose a core (it always takes the default, the
/// application's own), so the worker is made with pthread-3ds's
/// `pthread_attr_setprocessorid_np` (core 2 on a New 3DS; core 1 needs the
/// application's time limit set by the host). The thread is detached; it ends
/// when told to quit.
#[cfg(target_os = "horizon")]
mod horizon {
    use super::{run, Shared};
    use core::ffi::c_void;
    use std::sync::Arc;

    extern "C" {
        fn pthread_attr_init(attr: *mut u8) -> i32;
        fn pthread_attr_setstacksize(attr: *mut u8, size: usize) -> i32;
        fn pthread_attr_setprocessorid_np(attr: *mut u8, processor: i32) -> i32;
        fn pthread_create(
            thread: *mut u32,
            attr: *const u8,
            start: extern "C" fn(*mut c_void) -> *mut c_void,
            argument: *mut c_void,
        ) -> i32;
        fn pthread_detach(thread: u32) -> i32;
    }

    extern "C" fn start(argument: *mut c_void) -> *mut c_void {
        // SAFETY: `spawn` passed a Box<Arc<Shared>> it gave up.
        let shared = unsafe { Box::from_raw(argument as *mut Arc<Shared>) };
        run(*shared);
        core::ptr::null_mut()
    }

    /// The worker on `core`; false if the system refused (no such core).
    pub fn spawn(shared: Arc<Shared>, core: i32) -> bool {
        // Room for any pthread_attr_t (pthread-3ds keeps 12 bytes in it).
        let mut attr = [0u64; 8];
        let attr = attr.as_mut_ptr() as *mut u8;
        let argument = Box::into_raw(Box::new(shared)) as *mut c_void;
        let mut thread = 0u32;
        // SAFETY: plain C calls on a buffer larger than pthread_attr_t.
        unsafe {
            pthread_attr_init(attr);
            pthread_attr_setstacksize(attr, 128 * 1024);
            pthread_attr_setprocessorid_np(attr, core);
            if pthread_create(&mut thread, attr, start, argument) != 0 {
                drop(Box::from_raw(argument as *mut Arc<Shared>));
                return false;
            }
            pthread_detach(thread);
        }
        true
    }
}

impl PpuWorker {
    /// (The 3DS.) A worker on `core`, or None if the system refused it.
    #[cfg(target_os = "horizon")]
    pub fn on_core(core: i32) -> Option<PpuWorker> {
        let shared = Arc::new(Shared {
            state: AtomicU32::new(IDLE),
            epoch: AtomicU32::new(0),
            ppu: AtomicPtr::new(std::ptr::null_mut()),
            base: std::sync::Mutex::new(0),
            target: AtomicU32::new(0),
            done: AtomicU32::new(0),
            apu: AtomicPtr::new(std::ptr::null_mut()),
            apu_target: AtomicU32::new(0),
            apu_done: AtomicU32::new(0),
            apu_claimed: AtomicU32::new(0),
            #[cfg(feature = "wait-stats")]
            busy_us: AtomicU32::new(0),
            #[cfg(feature = "wait-stats")]
            visible_dots: AtomicU32::new(0),
        });
        if !horizon::spawn(shared.clone(), core) {
            return None;
        }
        Some(PpuWorker {
            shared,
            handle: None,
            base: 0,
            published: 0,
            apu_published: 0,
            #[cfg(feature = "wait-stats")]
            stats: Default::default(),
            #[cfg(feature = "wait-stats")]
            last_wait: Default::default(),
        })
    }

    pub fn new() -> PpuWorker {
        let shared = Arc::new(Shared {
            state: AtomicU32::new(IDLE),
            epoch: AtomicU32::new(0),
            ppu: AtomicPtr::new(std::ptr::null_mut()),
            base: std::sync::Mutex::new(0),
            target: AtomicU32::new(0),
            done: AtomicU32::new(0),
            apu: AtomicPtr::new(std::ptr::null_mut()),
            apu_target: AtomicU32::new(0),
            apu_done: AtomicU32::new(0),
            apu_claimed: AtomicU32::new(0),
            #[cfg(feature = "wait-stats")]
            busy_us: AtomicU32::new(0),
            #[cfg(feature = "wait-stats")]
            visible_dots: AtomicU32::new(0),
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
            apu_published: 0,
            #[cfg(feature = "wait-stats")]
            stats: Default::default(),
            #[cfg(feature = "wait-stats")]
            last_wait: Default::default(),
        }
    }

    /// Start a run: the worker may run `ppu` from now on, to published targets.
    /// The PPU must not move until [`PpuWorker::stop`].
    ///
    /// First the worker must have left the last run (STOPPING to IDLE). Without
    /// that, a worker held up between its reads of `apu_target` and `apu_claimed`
    /// took the last run's target with this run's zeroed claim, and ran that many
    /// clocks on the APU beside the CPU thread (2026-12-23: sound and the cycle
    /// count wrong, the sample buffer freed under the other thread).
    pub fn start(&mut self, ppu: &mut Ppu, apu: &mut Apu) {
        while self.shared.state.load(Ordering::Acquire) != IDLE {
            std::hint::spin_loop();
        }
        self.base = ppu.time;
        *self.shared.base.lock().unwrap() = self.base;
        self.published = 0;
        self.apu_published = 0;
        self.shared.target.store(0, Ordering::Relaxed);
        self.shared.done.store(0, Ordering::Relaxed);
        self.shared.apu_target.store(0, Ordering::Relaxed);
        self.shared.apu_done.store(0, Ordering::Relaxed);
        self.shared.apu_claimed.store(0, Ordering::Relaxed);
        self.shared.ppu.store(ppu as *mut Ppu, Ordering::Relaxed);
        self.shared.apu.store(apu as *mut Apu, Ordering::Relaxed);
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
    ///
    /// While it waits: the APU's quiet clocks no side has claimed, then the output
    /// filter's work ahead (`apu`), then the host's own (`idle`, called again
    /// while it returns true and the worker is still behind).
    pub fn join(
        &self,
        site: usize,
        mut apu: Option<&mut Apu>,
        mut idle: Option<&mut (dyn FnMut() -> bool + 'static)>,
    ) {
        let _ = site;
        let target = self.published;
        #[cfg(feature = "wait-stats")]
        {
            let mut stats = self.stats.get();
            stats.joins += 1;
            let behind = self.shared.done.load(Ordering::Acquire);
            if behind < target {
                stats.site_lag_ticks[site] += (target - behind) as u64;
                let start = std::time::Instant::now();
                while self.shared.done.load(Ordering::Acquire) < target {
                    if let Some(apu) = apu.as_deref_mut() {
                        if self.help_apu(apu) || self.help_filter(apu) {
                            continue;
                        }
                    }
                    if let Some(idle) = idle.as_deref_mut() {
                        if idle() {
                            continue;
                        }
                    }
                    std::hint::spin_loop();
                }
                let us = start.elapsed().as_micros() as u64;
                stats.waits += 1;
                stats.cpu_wait_us += us;
                stats.site_waits[site] += 1;
                stats.site_wait_us[site] += us;
                self.last_wait.set(((target - behind) as u64, us));
            }
            self.stats.set(stats);
        }
        #[cfg(not(feature = "wait-stats"))]
        while self.shared.done.load(Ordering::Acquire) < target {
            if let Some(apu) = apu.as_deref_mut() {
                if self.help_apu(apu) || self.help_filter(apu) {
                    continue;
                }
            }
            if let Some(idle) = idle.as_deref_mut() {
                if idle() {
                    continue;
                }
            }
            std::hint::spin_loop();
        }
    }

    /// While the CPU thread waits for the PPU, with the APU this side's (every
    /// clock handed over done: only this thread hands more, and it is here): a
    /// few of the outputs the host's next `take_samples` will return, computed
    /// now (`Apu::filter_ahead`). True if it computed any.
    #[inline(always)]
    fn help_filter(&self, apu: &mut Apu) -> bool {
        self.shared.apu_done.load(Ordering::Acquire) >= self.apu_published && apu.filter_ahead(2)
    }

    /// While the CPU thread waits for the PPU: the quiet clocks handed over that
    /// no side has claimed, claimed and run here (`apu`: the APU the worker was
    /// given), after those before them. True if it ran any.
    #[inline(always)]
    fn help_apu(&self, apu: &mut Apu) -> bool {
        let target = self.apu_published;
        let claimed = self.shared.apu_claimed.load(Ordering::Acquire);
        if claimed >= target
            || self
                .shared
                .apu_claimed
                .compare_exchange(claimed, target, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return false;
        }
        while self.shared.apu_done.load(Ordering::Acquire) < claimed {
            std::hint::spin_loop();
        }
        apu.run_quiet(target - claimed);
        self.shared.apu_done.store(target, Ordering::Release);
        true
    }

    /// Let the worker run the APU's quiet clocks up to `total` since the run began
    /// (all counted inside the quiet window the APU gave, in order).
    #[inline(always)]
    pub fn publish_apu(&mut self, total: u32) {
        if total > self.apu_published {
            self.apu_published = total;
            self.shared.apu_target.store(total, Ordering::Release);
        }
    }

    /// The clocks handed to the worker so far this run.
    #[inline(always)]
    pub fn apu_published(&self) -> u32 {
        self.apu_published
    }

    /// Every quiet clock handed over run: those the worker has not claimed are
    /// claimed and run here (on `apu`, the APU the worker was given), after the
    /// worker's; the caller may then touch the APU until it hands over more.
    #[inline(always)]
    pub fn finish_apu(&self, apu: &mut Apu) {
        let target = self.apu_published;
        loop {
            let claimed = self.shared.apu_claimed.load(Ordering::Acquire);
            if claimed >= target {
                break;
            }
            if self
                .shared
                .apu_claimed
                .compare_exchange(claimed, target, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                while self.shared.apu_done.load(Ordering::Acquire) < claimed {
                    std::hint::spin_loop();
                }
                apu.run_quiet(target - claimed);
                self.shared.apu_done.store(target, Ordering::Release);
                return;
            }
        }
        self.join_apu();
    }

    /// Wait until every quiet clock handed over has run.
    #[inline(always)]
    pub fn join_apu(&self) {
        let target = self.apu_published;
        while self.shared.apu_done.load(Ordering::Acquire) < target {
            std::hint::spin_loop();
        }
    }

    /// (Feature `wait-stats`, measuring only.) The time so far; read joined.
    #[cfg(feature = "wait-stats")]
    pub fn stats(&self) -> WaitStats {
        let mut stats = self.stats.get();
        stats.worker_busy_us = self.shared.busy_us.load(Ordering::Acquire) as u64;
        stats.worker_visible_dots = self.shared.visible_dots.load(Ordering::Acquire) as u64;
        stats
    }

    /// End a run: joined, and the worker told to rest (`start` waits until it does).
    pub fn stop(&mut self) {
        self.join(9, None, None);
        self.join_apu();
        self.shared.state.store(STOPPING, Ordering::Release);
        self.shared
            .ppu
            .store(std::ptr::null_mut(), Ordering::Relaxed);
        self.shared
            .apu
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
    #[cfg(feature = "wait-stats")]
    let mut busy_ns = 0u64;
    let mut done = 0u32;
    let mut base = 0i64;
    let mut epoch = 0u32;
    // When the worker last went idle: it spins for IDLE_SPIN before it sleeps, so
    // the next run call (a frame later, after the host's own work) finds it awake.
    let mut idle_since: Option<std::time::Instant> = None;
    loop {
        match shared.state.load(Ordering::Acquire) {
            QUIT => return,
            STOPPING => {
                // Nothing read in the last run is used after this. (A compare and
                // swap: QUIT may have come meanwhile.)
                let _ = shared.state.compare_exchange(
                    STOPPING,
                    IDLE,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
            ACTIVE => {
                idle_since = None;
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
                    #[cfg(feature = "wait-stats")]
                    let (start, before) = (
                        std::time::Instant::now(),
                        visible_position(unsafe { &*ppu }),
                    );
                    unsafe { (*ppu).run_to(base + target as i64) };
                    #[cfg(feature = "wait-stats")]
                    {
                        let after = visible_position(unsafe { &*ppu });
                        shared
                            .visible_dots
                            .fetch_add((after - before) as u32, Ordering::Relaxed);
                        busy_ns += start.elapsed().as_nanos() as u64;
                        shared
                            .busy_us
                            .store((busy_ns / 1000) as u32, Ordering::Relaxed);
                    }
                    done = target;
                    shared.done.store(done, Ordering::Release);
                }
                // The APU's quiet clocks handed over since, if no one has claimed
                // them, and only once the PPU is at its target: the PPU's lag is
                // what the CPU thread waits for at vblank (the CPU thread claims
                // the rest when it needs the APU, or while it waits).
                let apu_target = shared.apu_target.load(Ordering::Acquire);
                let claimed = shared.apu_claimed.load(Ordering::Acquire);
                if shared.target.load(Ordering::Acquire) <= done
                    && apu_target > claimed
                    && shared
                        .apu_claimed
                        .compare_exchange(claimed, apu_target, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    while shared.apu_done.load(Ordering::Acquire) < claimed {
                        std::hint::spin_loop();
                    }
                    let apu = shared.apu.load(Ordering::Relaxed);
                    // SAFETY (the module's note): the CPU thread touches the APU
                    // only after these clocks are done, and reads only its own
                    // copies of the APU's outputs meanwhile; the clocks are quiet.
                    unsafe { (*apu).run_quiet(apu_target - claimed) };
                    shared.apu_done.store(apu_target, Ordering::Release);
                } else if target <= done {
                    std::hint::spin_loop();
                }
            }
            _ => {
                let since = *idle_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() < IDLE_SPIN {
                    std::hint::spin_loop();
                    continue;
                }
                // Then parked; on the 3DS (no std handle to unpark it) it yields,
                // on a core of its own.
                #[cfg(not(target_os = "horizon"))]
                std::thread::park();
                #[cfg(target_os = "horizon")]
                std::thread::yield_now();
            }
        }
    }
}

/// How long an idle worker spins before it sleeps: longer than a host's work
/// between two run calls (a frame's picture and samples taken), so waking it is
/// not on every frame's path.
const IDLE_SPIN: std::time::Duration = std::time::Duration::from_millis(2);

/// (Feature `wait-stats`, measuring only.) Visible-line dots since power, as of
/// the PPU's position.
#[cfg(feature = "wait-stats")]
pub fn visible_position(ppu: &Ppu) -> u64 {
    const VISIBLE: u64 = 240 * 341;
    let here = if (0..240).contains(&ppu.line) {
        ppu.line as u64 * 341 + ppu.dot as u64
    } else if ppu.line >= 240 {
        VISIBLE
    } else {
        0
    };
    ppu.frame * VISIBLE + here
}
