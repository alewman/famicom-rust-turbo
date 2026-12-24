// SPDX-License-Identifier: MIT
//! A Rust Famicom/NES board transcribed from
//! [famicom-python](https://github.com/alewman/famicom-python) at `fe89099`
//! (the old tag `famicom-rust-pin-1`) and proven equivalent, on the gate's
//! cases, to famicom-python `c52a6d3` by a lockstep gate (scripts/lockstep.py).
//!
//! Each module is the transcription of one `famicom_python/*.py` module, with
//! the same names and the hardware comments' sources carried over (the
//! reference's comments hold the full reasoning). Where Rust forced a
//! difference, the module header says so. The CPU is 6502-rust (crate
//! `sixfiveohtwo`), its RP2A03.

// Each mapper module's `build` hands the image back (`Err(image)`) when the
// number is not its own, so the next module can try it: a large Err by design.
#![allow(clippy::result_large_err)]

pub mod apu;
pub mod board;
pub mod cartridge;
pub mod dual;
pub mod fds_auto;
pub mod host;
pub mod joypad;
pub mod machine;
pub mod peripherals;
pub mod playchoice;
pub mod ppu;
pub mod state;
pub mod supervisor;
pub mod system;
pub mod testrom;
pub mod video;
pub mod vs;
#[cfg(feature = "threads")]
pub mod worker;

pub use board::Board;
pub use machine::Machine;
pub use system::System;

pub(crate) fn peripherals_nes_only(device: u8) -> bool {
    peripherals::nes_only(device)
}

/// The reference's checkout, where the run-time data the board reads lives
/// (pally's palettes, nes20db): `FAMICOM_REFERENCE`, else this repository's
/// `external/famicom-python`.
///
/// The repository is found at run time, never baked into the build (a wasm
/// build would otherwise carry its build machine's path): `CARGO_MANIFEST_DIR`
/// when cargo runs the program, else the nearest directory above the running
/// executable (target/release/..., target/release/deps/...) that holds
/// `external/famicom-python`, else that path relative to the working directory.
pub fn reference_checkout() -> std::path::PathBuf {
    use std::path::PathBuf;
    if let Ok(path) = std::env::var("FAMICOM_REFERENCE") {
        return PathBuf::from(path);
    }
    let inside = PathBuf::from("external/famicom-python");
    if let Ok(root) = std::env::var("CARGO_MANIFEST_DIR") {
        return PathBuf::from(root).join(inside);
    }
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1) {
            if dir.join(&inside).is_dir() {
                return dir.join(inside);
            }
        }
    }
    inside
}

/// (Feature `ppu-ticks`, measuring only.) Time in the PPU's `run_to` by kind of
/// work, and the dots each ran: for a device without a profiler. The counters
/// are plain (not atomic): read them from a single-threaded run, or after the
/// threads have joined. The timer itself costs (an SVC on the 3DS) per span.
#[cfg(feature = "ppu-ticks")]
pub mod ticks {
    use std::cell::UnsafeCell;
    pub const REGIONS: usize = 6;
    pub const NAMES: [&str; REGIONS] = [
        "run_to, all of it",
        "pixel_span (dots 2-256)",
        "  of it evaluate_span",
        "sprite_span (dots 257-340)",
        "rendering off or vblank, in bulk",
        "step, a dot at a time (the rest)",
    ];
    pub const ALL: usize = 0;
    pub const PIXEL: usize = 1;
    pub const EVALUATE: usize = 2;
    pub const SPRITE: usize = 3;
    pub const BULK: usize = 4;
    pub const STEP: usize = 5;
    /// Ticks, dots and calls by region.
    pub struct Counters(UnsafeCell<[[u64; REGIONS]; 3]>);
    // SAFETY: measuring only, as the module says: written by the thread running
    // the PPU, read once the run is over.
    unsafe impl Sync for Counters {}
    pub static COUNTERS: Counters = Counters(UnsafeCell::new([[0; REGIONS]; 3]));

    #[inline(always)]
    pub fn add(region: usize, ticks: u64, dots: u64) {
        // SAFETY: see Counters.
        unsafe {
            let c = &mut *COUNTERS.0.get();
            c[0][region] += ticks;
            c[1][region] += dots;
            c[2][region] += 1;
        }
    }

    /// (ticks, dots, calls) by region, and the counters zeroed.
    pub fn take() -> [[u64; REGIONS]; 3] {
        // SAFETY: see Counters.
        unsafe { std::mem::replace(&mut *COUNTERS.0.get(), [[0; REGIONS]; 3]) }
    }

    /// The ARM11's system tick (svcGetSystemTick).
    #[cfg(target_os = "horizon")]
    pub const TICKS_PER_SECOND: f64 = 268_111_856.0;
    #[cfg(target_os = "horizon")]
    #[inline(always)]
    pub fn now() -> u64 {
        let (lo, hi): (u32, u32);
        // SAFETY: svcGetSystemTick (SVC 0x28) returns the tick in r0 and r1; the
        // kernel may change the other caller-saved registers (it left r2 holding
        // a CPSR on the device: a data abort), hence clobber_abi("C").
        unsafe {
            core::arch::asm!("svc 0x28", out("r0") lo, out("r1") hi, clobber_abi("C"), options(nostack))
        };
        (hi as u64) << 32 | lo as u64
    }
    #[cfg(not(target_os = "horizon"))]
    pub const TICKS_PER_SECOND: f64 = 1e9;
    #[cfg(not(target_os = "horizon"))]
    pub fn now() -> u64 {
        use std::sync::OnceLock;
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_nanos() as u64
    }
}

/// (Turbo.) Measurement only (feature `ablation`), never for results: each switch
/// leaves a part's work out, so a device with no profiler (the 3DS) shows the
/// part's share of the time by how much faster a run goes without it. The output
/// is wrong while one is on.
#[cfg(feature = "ablation")]
pub mod ablation {
    use std::sync::atomic::AtomicBool;
    /// The APU is not clocked (its IRQs, DMC and sound stop; only its get/put
    /// phase alternates, which the DMA waits on).
    pub static SKIP_APU: AtomicBool = AtomicBool::new(false);
    /// `pixel_span` does not compose or draw its pixels (the fetches, sprite
    /// evaluation and scrolling still run).
    pub static SKIP_PIXELS: AtomicBool = AtomicBool::new(false);
    /// Exact switches, for timing a step on a device without a profiler: the
    /// quiet APU's closed form off (every quiet clock through the loop), and a
    /// plain tile through `tile_pixels` instead of `tile_plain`.
    pub static NO_APU_SKIP: AtomicBool = AtomicBool::new(false);
    pub static NO_TILE_PLAIN: AtomicBool = AtomicBool::new(false);
}
