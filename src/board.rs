// SPDX-License-Identifier: MIT
//! The console board: the CPU bus, open bus, the ports, DMA, and the one
//! clock (`board.py`; its module notes give the design).
//!
//! The board is the 6502's [`Bus`]: each call is one CPU cycle, which moves
//! the clock on by `cpu_divider` ticks, runs the PPU's dots up to the access,
//! clocks the APU once, performs the access, and updates the CPU's interrupt
//! inputs as they stand at the cycle's end. DMA (OAM and DMC) runs inside
//! the CPU's stalled read.
//!
//! Differences forced by Rust: the reference's `cpu` and its interrupt
//! callables are reached through the [`Frame`] each bus call receives; the
//! cartridge is owned by the PPU (`ppu.cart`); the bus observers are one
//! optional log of packed cycles ([`Board::bus_log`]), the lockstep gate's
//! tap. The reference's Vs. mainboard is both its `vs` and its `expansion`;
//! here it is [`Board::vs`] alone, called where the expansion device would be
//! while no other device is plugged there (as the reference's `expansion` is
//! the mainboard until something replaces it), and saved in the expansion's
//! place in a state.

use crate::apu::{AnalogueStage, Apu};
use crate::cartridge::Cartridge;
use crate::fds_auto::AutoDisk;
use crate::joypad::StandardController;
use crate::machine::Machine;
use crate::peripherals::{ExpansionDevice, PortDevice};
use crate::playchoice::PlayChoicePad;
use crate::ppu::Ppu;
use crate::vs::{Side, VsMainboard, VsStick};
use sixfiveohtwo::{Bus, Frame};

/// When the PPU sees a register read or write: two dots into its CPU cycle.
pub const PPU_ACCESS_TICKS: i64 = 8;

/// One CPU-bus cycle as the observers see it, packed as the gate's
/// reference script packs it: `t << 25 | write << 24 | address << 8 | value`.
pub fn pack_cycle(write: bool, address: u16, value: u8, t: i64) -> u64 {
    ((t as u64) << 25) | ((write as u64) << 24) | ((address as u64) << 8) | value as u64
}

pub struct Board {
    pub machine: Machine,
    pub cycle_ticks: i64,
    pub ram: [u8; 0x800],
    pub ppu: Ppu,
    pub apu: Apu,
    pub analogue: AnalogueStage,
    pub pads: [Box<dyn PortDevice>; 2],
    pub expansion: Option<Box<dyn ExpansionDevice>>,
    /// A Vs. System mainboard (vs.rs): it stands where the expansion-port
    /// device does, drives every line of $4016/$4017, and answers
    /// $4020-$7FFF before the ROM sockets do. None on any other console.
    pub vs: Option<Box<VsMainboard>>,
    pub microphone: bool,
    has_microphone: bool,
    open_lines: [u8; 2],
    /// Master ticks at the end of the last CPU cycle.
    pub t: i64,
    pub data_bus: u8,
    pub internal_bus: u8,
    undriven: bool,
    pad_oe: i32,
    oe_per_cycle: bool,
    oam_dma_page: Option<u8>,
    halts_on_opcode: bool,
    pub opcode_read: bool,
    strobe: Option<u8>,
    irq: bool,
    nmi: bool,
    /// One more source on the wired-OR /IRQ line: the other side's OUT1 on
    /// a Vs. DualSystem (dual.rs). False on every other machine.
    pub external_irq: bool,
    ppu_access: i64,
    snoop_reads: bool,
    latches_reads: bool,
    counts_m2: bool,
    route_audio: bool,
    /// (Turbo, for tests.) No run catches up: the PPU, the APU and the cartridge at every
    /// cycle, as inherited. Not state.
    pub every_cycle: bool,
    /// Every CPU-bus cycle (not the DMA's), packed by [`pack_cycle`], while Some.
    pub bus_log: Option<Vec<u64>>,
    /// Disk changes as the program asks for them, while Some (`fds_auto.py`'s
    /// observer): called after each CPU-bus cycle, after `bus_log`.
    pub auto_disk: Option<Box<AutoDisk>>,
    /// (Turbo.) The PPU may run late, caught up only when something can see it
    /// ([`Board::begin_catch_up`]); off, it runs to every cycle as inherited.
    catch_up: bool,
    /// (Turbo.) Catch the PPU up on the first cycle at or after this time
    /// ([`Ppu::next_due`]); `i64::MIN` while catch-up is off (every cycle).
    ppu_due: i64,
    /// (Turbo.) This run's catch-up is for a `ppu_deferrable` board, not a
    /// passive one: the PPU is also caught up before `irq_quiet_until`.
    cart_due: bool,
    /// (Turbo.) With `cart_due`: the cartridge's IRQ line as of the last time this
    /// side ran the PPU or wrote at $8000-$FFFF, the only times it changes (the
    /// worker never runs to a fetch that could raise it), read instead of
    /// asking the cartridge every cycle.
    cart_irq_seen: bool,
    /// (Turbo.) The cartridge may raise IRQ (not `irq_never`); when false the
    /// end of each cycle does not ask it.
    cart_irq: bool,
    /// (Turbo.) A copy of the PRG ROM of a board that gives `prg_rom_pages`
    /// (taken once: it is never written), and its pages as they stand; read
    /// directly while `prg_direct` (catch-up on, the board passive).
    prg_rom: Vec<u8>,
    prg_pages: [usize; 4],
    /// The end of the addresses from $8000 read so: 0, all ($10000), or $FFFA for a late board.
    prg_end: u32,
    /// (Turbo, step 28.) A late board's run (`Cartridge::late_begin`).
    late: bool,
    late_low: bool,
    /// Its run's beginning; and whether a write may have moved its sound's level, which the
    /// next cycle takes over.
    late_from: i64,
    level_moved: bool,
    /// (Turbo, step 33.) Its sound is heard, and moves by itself: the APU's clocks are run
    /// between the chip's changes (`loud_flush`), `apu_at` the end of the last cycle clocked.
    loud: bool,
    apu_at: i64,
    /// (Step 31.) With `late`: the end of the cycle that may bring its line up by itself.
    late_irq_at: i64,
    /// (Turbo.) Moved on by every CPU cycle that is more than a read of RAM or of the
    /// PRG copy: a write, any other read, a stall (`idle_loop`).
    pub(crate) marks: u32,
    /// (Turbo, step 24.) What $2002 gave last, and how often it gave the same again.
    status_seen: u8,
    pub(crate) status_polls: u32,
    /// (Turbo, step 26.) `plain_from_here`; and whether the cartridge does nothing at all
    /// on a write below $2000 (`Cartridge::ram_writes_pass`).
    plain_until: i64,
    ram_writes_pass: bool,
    /// (Turbo, step 25.) `begin_catch_up`'s `end` and `frame`.
    run_end: i64,
    run_frame: u64,
    /// (Turbo.) The PPU's NMI output and frame count as of the last time this
    /// side ran or touched the PPU (`ppu_seen`); they change only then, and the
    /// CPU side reads these, never the PPU's own (docs/multicore-design.md).
    ppu_nmi: bool,
    ppu_frame: u64,
    /// (Turbo, feature `threads`, prototype.) The PPU's pending work on another
    /// core (worker.rs): `threaded` the host's choice, `threads_on` this run's.
    #[cfg(feature = "threads")]
    worker: Option<crate::worker::PpuWorker>,
    #[cfg(feature = "threads")]
    threaded: bool,
    #[cfg(feature = "threads")]
    threads_on: bool,
    #[cfg(feature = "threads")]
    publish_at: i64,
    /// (Turbo, threads.) CPU cycles between publishes (64 unless the host sets it).
    #[cfg(feature = "threads")]
    publish_cycles: i64,
    /// (Turbo, threads.) The APU's quiet clocks go to the worker this run (not with
    /// expansion audio, whose level the board sets every cycle), and how many of
    /// them had been handed over at the last flush.
    #[cfg(feature = "threads")]
    apu_offload: bool,
    #[cfg(feature = "threads")]
    apu_given_at_flush: u32,
    /// (wait-stats) The event joins that waited, by the PPU line they ran to:
    /// (waits, ticks behind, microseconds).
    #[cfg(feature = "wait-stats")]
    pub event_waits: std::collections::BTreeMap<i32, (u64, u64, u64)>,
    /// (wait-stats) When this run began, and the worker's busy microseconds then;
    /// summed to each vblank wait: (waits, CPU microseconds, worker busy microseconds).
    #[cfg(feature = "wait-stats")]
    run_began: Option<(std::time::Instant, u64)>,
    #[cfg(feature = "wait-stats")]
    pub to_vblank: (u64, u64, u64),
    /// (Turbo, threads, the 3DS.) The core the worker is made on.
    #[cfg(feature = "threads")]
    worker_core: i32,
    /// (Turbo, threads.) The host's work for the CPU thread's waits (`set_idle_work`).
    #[cfg(feature = "threads")]
    idle_work: Option<Box<dyn FnMut() -> bool>>,
    /// (Turbo.) The APU's get/put phase as of this cycle (it alternates every
    /// cycle); the board reads this, never the APU's own, which may be behind.
    put: bool,
    /// (Turbo.) Clocks the APU owes (counted while quiet, run in order before
    /// anything looks at it), and the last cycle time they may be counted for.
    apu_pending: u32,
    apu_quiet_until: i64,
    /// (Turbo.) The APU's outputs the board reads every cycle (its IRQ line, the
    /// DMC's DMA request and abort), as of the last time this side ran or touched
    /// it (`apu_seen`): the deferred quiet clocks never change them. The board
    /// clears the abort here; `apu_flush` hands it back before the APU runs.
    apu_irq: bool,
    apu_dmc_request: bool,
    apu_dmc_abort: bool,
    /// (Turbo, the CPU's bus.) This run's cycles may take `read_byte`'s plain path:
    /// catch-up on, and nothing else that looks at every cycle (no M2 count, no
    /// snooped reads, no expansion audio; the bus log the path writes itself, so
    /// the gate, which reads it, sees this path). Set when a run begins.
    plain: bool,
}

impl Board {
    pub fn new(machine: Machine, cartridge: Box<dyn Cartridge>) -> Board {
        let power = machine.power_on.clone();
        let timing = machine.timing.clone();
        let snoop_reads = cartridge.snoops_cpu_reads();
        let latches_reads = cartridge.latches_reads();
        let counts_m2 = cartridge.counts_m2();
        let route_audio = machine.famicom_audio_through_cart && cartridge.expansion_audio();
        let mut cartridge = cartridge;
        if route_audio {
            cartridge.connect_audio();
        }
        let cart_irq = !cartridge.irq_never();
        let (prg_rom, prg_pages) = match (cartridge.prg_rom_pages(), cartridge.prg_rom_all()) {
            (Some((rom, pages)), _) => (rom.to_vec(), pages),
            (None, Some(rom)) => (rom.to_vec(), [0; 4]),
            (None, None) => (Vec::new(), [0; 4]),
        };
        let mut ppu = Ppu::new(timing.clone(), cartridge, machine.ppu_latch_decay_seconds);
        ppu.palette = power.palette;
        ppu.status = power.ppustatus & 0xE0;
        ppu.dot = power.ppu_dot;
        ppu.time = power.ppu_ticks;
        let mut apu = Apu::new(
            power.apu_put_first,
            44100,
            machine.apu_tables,
            machine.dmc_unexpected_reload_bug,
            machine.dmc_late_stop,
        );
        apu.dmc.timer = power.dmc_timer;
        apu.set_cpu_rate(timing.master_hz / timing.cpu_divider as f64);
        let analogue = AnalogueStage::new(
            apu.sample_rate(),
            &machine.audio_high_pass_hz,
            machine.audio_low_pass_hz,
        );
        let mut pads: [Box<dyn PortDevice>; 2] = [
            Box::new(StandardController::default()),
            Box::new(StandardController::default()),
        ];
        let mut open_lines = [0xE0 | machine.pad_open_bus.0, 0xE0 | machine.pad_open_bus.1];
        let mut vs = None;
        if let Some(side) = machine.vs_side {
            vs = Some(Box::new(VsMainboard::new(
                Side::from_name(side),
                timing.master_hz,
                None,
            )));
            pads = [Box::new(VsStick::default()), Box::new(VsStick::default())];
            open_lines = [0, 0];
        }
        if machine.playchoice {
            // The panel's two shift registers (playchoice.rs): player 2 has no
            // Select or Start.
            pads = [
                Box::new(PlayChoicePad::new(true)),
                Box::new(PlayChoicePad::new(false)),
            ];
        }
        Board {
            cycle_ticks: timing.cpu_divider,
            ram: [power.ram_fill; 0x800],
            ppu,
            apu,
            analogue,
            pads,
            expansion: None,
            vs,
            microphone: false,
            has_microphone: machine.microphone,
            open_lines,
            t: 0,
            data_bus: 0,
            internal_bus: 0,
            undriven: false,
            pad_oe: -1,
            oe_per_cycle: machine.joypad_oe_per_cycle,
            oam_dma_page: None,
            halts_on_opcode: machine.dma_halts_on_opcode,
            opcode_read: false,
            strobe: None,
            irq: false,
            nmi: false,
            external_irq: false,
            ppu_access: timing.ppu_access_ticks - timing.cpu_divider,
            snoop_reads,
            latches_reads,
            counts_m2,
            route_audio,
            every_cycle: false,
            bus_log: None,
            auto_disk: None,
            catch_up: false,
            ppu_due: i64::MIN,
            cart_irq,
            cart_due: false,
            cart_irq_seen: false,
            prg_rom,
            prg_pages,
            prg_end: 0,
            late: false,
            late_low: false,
            late_from: 0,
            level_moved: false,
            loud: false,
            apu_at: 0,
            late_irq_at: i64::MAX,
            marks: 0,
            status_seen: 0x80,
            status_polls: 0,
            plain_until: i64::MIN,
            ram_writes_pass: false,
            run_end: i64::MIN,
            run_frame: 0,
            ppu_nmi: false,
            ppu_frame: 0,
            #[cfg(feature = "threads")]
            worker: None,
            #[cfg(feature = "threads")]
            threaded: std::env::var_os("FAMICOM_TURBO_THREADS").is_some(),
            #[cfg(feature = "threads")]
            threads_on: false,
            #[cfg(feature = "threads")]
            publish_at: 0,
            #[cfg(feature = "threads")]
            publish_cycles: 64,
            #[cfg(feature = "threads")]
            apu_offload: false,
            #[cfg(feature = "threads")]
            apu_given_at_flush: 0,
            #[cfg(feature = "wait-stats")]
            event_waits: Default::default(),
            #[cfg(feature = "wait-stats")]
            run_began: None,
            #[cfg(feature = "wait-stats")]
            to_vblank: (0, 0, 0),
            #[cfg(feature = "threads")]
            worker_core: 2,
            #[cfg(feature = "threads")]
            idle_work: None,
            put: false,
            apu_pending: 0,
            apu_quiet_until: i64::MIN,
            apu_irq: false,
            apu_dmc_request: false,
            apu_dmc_abort: false,
            plain: false,
            machine,
        }
    }

    // -- turbo: the PPU caught up when something can see it ----------------

    /// Catch-up on, for one run of the CPU ([`crate::System`]'s run calls), when
    /// nothing attached can see the PPU run late: a cartridge that says it is
    /// passive on the PPU side (`ppu_passive`), standard controllers in both ports
    /// (the others read the picture or the PPU's time), no expansion device that does so, no
    /// Vs. mainboard and no disk-change observer. Otherwise nothing changes: the
    /// PPU runs to every cycle as inherited.
    ///
    /// The run goes on for another whole instruction while the time is before `end` and the
    /// PPU's frame count before `frame` (`i64::MIN`: it may stop at any).
    pub fn begin_catch_up(&mut self, end: i64, frame: u64) {
        (self.run_end, self.run_frame) = (end, frame);
        let passive = self.ppu.cart.ppu_passive();
        let deferrable = self.ppu.cart.ppu_deferrable();
        let alone = !self.every_cycle
            && self
                .expansion
                .as_ref()
                .is_none_or(|device| !device.looks_at_ppu())
            && self.vs.is_none()
            && self.auto_disk.is_none()
            && self
                .pads
                .iter_mut()
                .all(|pad| pad.as_any_mut().is::<StandardController>());
        // (Step 31: a passive board's own clock too.)
        self.late = alone
            && !deferrable
            && (!passive || self.counts_m2)
            && self.ppu.cart.late_begin(self.t);
        self.catch_up = alone && (passive || deferrable || self.late);
        self.late_low = self.late && self.ppu.cart.late_low();
        self.ppu.tell_time = self.late_low;
        self.ppu.latching = deferrable && self.catch_up && self.ppu.cart.latch_view().is_some();
        self.late_irq_from(self.t);
        self.late_from = self.t;
        self.level_moved = false;
        self.apu_at = self.t;
        self.loud = self.late && self.route_audio && !self.ppu.cart.silent();
        if self.late && self.route_audio {
            self.apu.expansion = self.ppu.cart.expansion();
        }
        self.cart_due = self.catch_up && (!passive || self.late);
        self.ppu_due = if self.catch_up {
            self.next_due()
        } else {
            i64::MIN
        };
        self.refresh_prg_pages();
        self.refresh_chr_view();
        self.ppu.a12_level = if self.catch_up {
            self.ppu.cart.a12_edges_only()
        } else {
            None
        };
        self.ppu_seen();
        self.put = self.apu.put;
        self.apu_seen();
        self.apu_pending = 0;
        let t = self.t;
        self.apu_reschedule(t);
        self.plain = self.catch_up
            && !self.snoop_reads
            && (self.late || (!self.counts_m2 && !self.route_audio));
        // The first cycle finds out.
        self.plain_until = i64::MIN;
        self.ram_writes_pass = self.ppu.cart.ram_writes_pass();
        #[cfg(feature = "threads")]
        {
            // A deferrable board's fetches touch the cartridge (MMC3: its A12 filter
            // and counter) from the worker. The CPU side touches those only joined
            // (writes at $8000-$FFFF; `next_due`'s `irq_quiet_until` after a catch
            // up), and the worker never runs to `ppu_due`, which is before any
            // fetch could raise the IRQ: it never changes what `irq()` returns.
            // The CPU side's other uses (PRG reads, PRG RAM writes, `irq()`) are
            // other memory. (The prototype's soundness note applies here too.)
            self.threads_on = self.threaded && self.catch_up;
            if self.threads_on && self.worker.is_none() {
                #[cfg(target_os = "horizon")]
                {
                    self.worker = crate::worker::PpuWorker::on_core(self.worker_core);
                    if self.worker.is_none() {
                        // The system refused the core: one thread, for good.
                        self.threaded = false;
                        self.threads_on = false;
                    }
                }
                #[cfg(not(target_os = "horizon"))]
                {
                    self.worker = Some(crate::worker::PpuWorker::new());
                }
            }
            if self.threads_on {
                self.apu_offload = (!self.route_audio || self.late) && !self.loud;
                self.apu_given_at_flush = 0;
                if let Some(worker) = &mut self.worker {
                    worker.start(&mut self.ppu, &mut self.apu);
                    #[cfg(feature = "wait-stats")]
                    {
                        self.run_began =
                            Some((std::time::Instant::now(), worker.stats().worker_busy_us));
                    }
                }
                self.publish_at = self.t;
            }
        }
    }

    /// (Turbo, feature `threads`.) Run the PPU's pending work on a second core in
    /// catch-up runs (the host's choice; FAMICOM_TURBO_THREADS sets it too).
    #[cfg(feature = "threads")]
    pub fn set_threaded(&mut self, on: bool) {
        self.threaded = on;
    }

    /// (Turbo, feature `threads`, the 3DS.) The core the worker is made on (2 on a
    /// New 3DS; 1 needs the application's time limit, `APT_SetAppCpuTimeLimit`).
    /// Before the first threaded run.
    #[cfg(feature = "threads")]
    pub fn set_worker_core(&mut self, core: i32) {
        self.worker_core = core;
    }

    /// (Turbo, feature `threads`.) Work of the host's own for the CPU thread's
    /// waits for the worker (drawing the last picture, say): called while a join
    /// waits, after the board's own work there, again while it returns true and
    /// the worker is still behind. It must not touch the console: it runs inside
    /// a CPU cycle. None by default.
    #[cfg(feature = "threads")]
    pub fn set_idle_work(&mut self, work: Option<Box<dyn FnMut() -> bool>>) {
        self.idle_work = work;
    }

    #[cfg(feature = "wait-stats")]
    fn timing_vblank_line(&self) -> i32 {
        self.ppu.timing.vblank_line
    }

    /// (Turbo, feature `threads`, measuring.) CPU cycles between the targets the
    /// worker is given (64 by default): fewer, longer runs for it, against a
    /// longer stretch the CPU thread runs itself after a join.
    #[cfg(feature = "threads")]
    pub fn set_publish_cycles(&mut self, cycles: i64) {
        self.publish_cycles = cycles.max(1);
    }

    /// (Turbo, feature `threads`.) Whether a worker thread exists (it was asked
    /// for and the system gave it its core).
    #[cfg(feature = "threads")]
    pub fn worker_running(&self) -> bool {
        self.worker.is_some()
    }

    /// (Feature `wait-stats`, measuring only.) Where the threaded runs' time went.
    #[cfg(feature = "wait-stats")]
    pub fn wait_stats(&self) -> Option<crate::worker::WaitStats> {
        self.worker.as_ref().map(|worker| worker.stats())
    }

    /// (Turbo.) The clocks the APU owes, run now, in order (before anything looks
    /// at it: a register access, the end of a run).
    #[inline(always)]
    fn apu_flush(&mut self) {
        // Turbo, threads: the clocks handed to the worker run there; wait for them,
        // and run the rest here, after them.
        #[allow(unused_mut)]
        let mut pending = self.apu_pending;
        #[cfg(feature = "threads")]
        if let Some(worker) = &self.worker {
            let given = worker.apu_published();
            if given != self.apu_given_at_flush {
                worker.finish_apu(&mut self.apu);
                pending -= given - self.apu_given_at_flush;
                self.apu_given_at_flush = given;
            }
        }
        // The board's copy of the abort is the one it cleared; the APU reads it
        // (quiet_clocks) and may set it.
        self.apu.dmc_abort = self.apu_dmc_abort;
        self.apu_pending = 0;
        if pending != 0 {
            // All counted inside the quiet window quiet_clocks gave.
            if self.loud {
                self.loud_flush(pending);
            } else {
                self.apu.run_quiet(pending);
            }
        }
    }

    /// (Turbo, step 33.) `n` quiet clocks with a late board's sound chip heard. One cycle at a
    /// time, a clock's sum takes the level the chip gives after the cycle before, then the
    /// chip has its own cycle: so a stretch over which the level stays is `run_quiet`'s.
    #[inline(never)]
    fn loud_flush(&mut self, n: u32) {
        let mut left = n;
        while left != 0 {
            let first = self.apu_at + self.cycle_ticks;
            self.ppu.cart.sound_until(first);
            self.apu.expansion = self.ppu.cart.expansion();
            let clocks = self.ppu.cart.sound_run(first, left);
            self.apu.run_quiet(clocks);
            self.apu_at += clocks as i64 * self.cycle_ticks;
            left -= clocks;
        }
    }

    /// (Turbo.) Copy what the board reads of the APU every cycle, after this side
    /// ran or touched it.
    #[inline(always)]
    fn apu_seen(&mut self) {
        self.apu_irq = self.apu.irq;
        self.apu_dmc_request = self.apu.dmc_request;
        self.apu_dmc_abort = self.apu.dmc_abort;
    }

    /// (Turbo.) After the APU has run or been touched at cycle time `t`: until when
    /// its clocks may be counted (catch-up runs only).
    #[inline(always)]
    fn apu_reschedule(&mut self, t: i64) {
        // (A sound chip on the cartridge heard: its level goes into the sum every cycle.)
        self.apu_quiet_until = if self.catch_up && (!self.route_audio || self.late) {
            t + self.apu.quiet_clocks() as i64 * self.cycle_ticks
        } else {
            i64::MIN
        };
    }

    /// (Turbo, threads.) Before this side touches the PPU: the worker has run it
    /// to the last published target and stays put until the next publish.
    #[inline(always)]
    fn ppu_join(&mut self, site: usize) {
        #[cfg(feature = "threads")]
        if self.threads_on {
            if let Some(worker) = &self.worker {
                // While it waits, this side runs the APU's quiet clocks the
                // worker has not taken, the output filter's work ahead, and the
                // host's idle work.
                worker.join(site, Some(&mut self.apu), self.idle_work.as_deref_mut());
            }
        }
        let _ = site;
    }

    /// (Turbo, threads.) Let the worker run the PPU to `t` (called only while
    /// `t` is before `ppu_due`), every so many cycles.
    #[inline(always)]
    fn ppu_publish(&mut self, t: i64) {
        #[cfg(feature = "threads")]
        if self.threads_on && t >= self.publish_at {
            self.publish_at = t + self.publish_cycles * self.cycle_ticks;
            if let Some(worker) = &mut self.worker {
                worker.publish(t);
                if self.apu_offload {
                    worker.publish_apu(self.apu_given_at_flush + self.apu_pending);
                }
            }
        }
        #[cfg(not(feature = "threads"))]
        let _ = t;
    }

    /// Copy what the CPU side reads of the PPU (its NMI output, its frame count)
    /// after this side has run or touched it.
    #[inline(always)]
    fn ppu_seen(&mut self) {
        self.ppu_nmi = self.ppu.nmi;
        self.ppu_frame = self.ppu.frame;
        if self.cart_due {
            self.cart_irq_seen = self.ppu.cart.irq();
        }
    }

    /// The PPU's frame count as this side last saw it ([`crate::System::run_frames`]).
    #[inline(always)]
    pub fn frame(&self) -> u64 {
        self.ppu_frame
    }

    /// The PRG pages as the cartridge has them now (after a write to it), and the
    /// PPU's CHR view (a catch-up run on a passive board; banks and mirroring
    /// change only on such writes).
    #[inline(always)]
    fn refresh_prg_pages(&mut self) {
        self.prg_end = 0;
        if self.catch_up && !self.prg_rom.is_empty() {
            // (None: a late board with RAM in a window now.)
            if let Some((_, pages)) = self.ppu.cart.prg_rom_pages() {
                self.prg_pages = pages;
                self.prg_end = if self.late_low { 0xFFFA } else { 0x10000 };
            }
        }
    }

    /// The PPU's CHR view as the cartridge has it now: when a run begins and
    /// after a write at $8000-$FFFF (a passive board's banks and mirroring change
    /// only there; its writes below, PRG RAM and AxROM's outer PRG bank, cannot).
    #[inline(always)]
    fn refresh_chr_view(&mut self) {
        if self.catch_up {
            self.ppu.chr_view = self.ppu.cart.chr_view();
        }
    }

    /// The PPU caught up to the last cycle and catch-up off: what every caller
    /// sees after a run call is what running the PPU every cycle leaves.
    pub fn end_catch_up(&mut self) {
        self.end_catch_up_at(self.t);
    }

    /// `end_catch_up`; the last cycle that is wholly over ended at `done` (a late board's
    /// run may have to end inside one).
    fn end_catch_up_at(&mut self, done: i64) {
        #[cfg(feature = "threads")]
        if self.threads_on {
            if let Some(worker) = &mut self.worker {
                worker.stop();
            }
            self.threads_on = false;
        }
        self.plain = false;
        self.plain_until = i64::MIN;
        self.apu_flush();
        self.apu_quiet_until = i64::MIN;
        let t = self.t;
        self.ppu.run_to(t);
        self.ppu_seen();
        self.catch_up = false;
        self.ppu.latching = false;
        self.cart_due = false;
        self.ppu_due = i64::MIN;
        self.prg_end = 0;
        if self.late {
            if self.route_audio && !self.loud && !self.level_moved && done > self.late_from {
                // What the last cycle's clock was given: the level after the one before it.
                // (Silent, but the chip's first mix makes its 0 a -0, which a state holds.)
                self.ppu.cart.late_until(done);
                self.apu.expansion = self.ppu.cart.expansion();
            }
            self.level_moved = false;
            self.loud = false;
            self.late = false;
            self.late_low = false;
            self.late_irq_at = i64::MAX;
            self.ppu.tell_time = false;
            self.ppu.cart.late_end(done);
        }
        self.ppu.chr_view = None;
        self.ppu.a12_level = None;
    }

    /// The cycle's PPU work for an access that does not touch the PPU: run it
    /// to `t` if the board could see the difference by now, else leave it.
    #[inline(always)]
    fn ppu_follow(&mut self, t: i64) {
        if t >= self.ppu_due {
            #[cfg(feature = "wait-stats")]
            let reached = std::time::Instant::now();
            self.ppu_join(0);
            self.ppu.run_to(t);
            #[cfg(feature = "wait-stats")]
            if let (Some(worker), Some((began, busy))) = (&self.worker, self.run_began) {
                if self.ppu.line == self.timing_vblank_line()
                    || self.ppu.line == self.timing_vblank_line() - 1
                {
                    let busy_now = worker.stats().worker_busy_us;
                    self.to_vblank.0 += 1;
                    self.to_vblank.1 += (reached - began).as_micros() as u64;
                    self.to_vblank.2 += busy_now - busy;
                }
            }
            #[cfg(feature = "wait-stats")]
            if let Some(worker) = &self.worker {
                let (lag, us) = worker.last_wait.take();
                if us != 0 || lag != 0 {
                    let entry = self.event_waits.entry(self.ppu.line).or_default();
                    entry.0 += 1;
                    entry.1 += lag;
                    entry.2 += us;
                }
            }
            self.ppu_seen();
            if self.catch_up {
                self.ppu_due = self.next_due();
            }
        } else {
            self.ppu_publish(t);
        }
    }

    /// (Turbo.) When the PPU must next be caught up: its own next event, and for
    /// a deferrable board, before its IRQ could change.
    #[inline(always)]
    fn next_due(&self) -> i64 {
        let due = self.ppu.next_due();
        if self.cart_due {
            let mut quiet = self.ppu.cart.irq_quiet_until(self.ppu.time);
            // Turbo (step 15): the PPU's bound on the same rises, when it has one;
            // both are lower bounds, so the later holds.
            if quiet != i64::MAX {
                if let Some((rises, min_low)) = self.ppu.cart.irq_a12_rises() {
                    quiet = quiet.max(self.ppu.a12_rise_bound(rises, min_low));
                }
            }
            due.min(quiet).min(self.late_irq_at)
        } else {
            due
        }
    }

    /// After an access that ran the PPU to `t` itself (a register, a bank
    /// write): when it next needs to be seen may have moved.
    #[inline(always)]
    fn ppu_rescheduled(&mut self) {
        self.ppu_seen();
        if self.catch_up {
            self.ppu_due = self.next_due();
        }
    }

    /// CPU cycles since power, DMA cycles included.
    pub fn cycles(&self) -> i64 {
        self.t / self.cycle_ticks
    }

    pub fn cart(&mut self) -> &mut dyn Cartridge {
        self.ppu.cart.as_mut()
    }

    pub fn power(&mut self) {
        self.apu.power();
        self.apu_seen();
        self.ppu.resetting = self.machine.ppu_reset_at_power;
        self.ppu_seen();
    }

    /// The reset button: the APU always, the PPU only where the console wires
    /// it, and the cartridge sees M2 stop.
    pub fn reset(&mut self) {
        self.apu_flush();
        self.apu.reset();
        self.apu_seen();
        if self.machine.reset_resets_ppu {
            self.ppu.reset();
        }
        if let Some(vs) = self.vs.as_mut() {
            vs.reset();
        }
        let t = self.t;
        self.ppu.cart.m2_gap(t);
        self.ppu_seen();
    }

    /// The mainboard pulls /IRQ low, or lets go (the CPU sees it at the
    /// next cycle's end).
    pub fn set_external_irq(&mut self, asserted: bool) {
        self.external_irq = asserted;
    }

    /// The host rate for [`Board::take_samples`] (44,100 Hz by default).
    pub fn set_sample_rate(&mut self, rate: i64) {
        self.apu.set_sample_rate(rate);
        self.analogue = AnalogueStage::new(
            rate,
            &self.machine.audio_high_pass_hz,
            self.machine.audio_low_pass_hz,
        );
    }

    /// Audio since the last call, through the console's fitted analogue stage.
    pub fn take_samples(&mut self) -> Vec<f64> {
        let samples = self.apu.take_samples();
        self.analogue.process(&samples)
    }

    // -- one CPU cycle -----------------------------------------------------

    fn begin_cycle(&mut self, address: u16, reading: bool) -> i64 {
        let t = self.t + self.cycle_ticks;
        self.t = t;
        if self.route_audio && (!self.late || self.level_moved) {
            // (Of a late board only after a write: `late_written`.)
            if self.level_moved {
                self.apu_flush();
                self.level_moved = false;
                // (A chip may take a write over in its next cycle only.)
                self.ppu.cart.sound_until(t);
            }
            self.apu.expansion = self.ppu.cart.expansion();
        }
        #[cfg(feature = "ablation")]
        let skip = crate::ablation::SKIP_APU.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(feature = "ablation"))]
        let skip = false;
        if self.catch_up && !skip && t <= self.apu_quiet_until {
            // Turbo: a quiet clock, counted (apu_flush runs it later, in order).
            self.apu_pending += 1;
            self.put = !self.put;
        } else {
            self.apu_flush();
            if self.loud {
                self.ppu.cart.sound_until(t);
                self.apu.expansion = self.ppu.cart.expansion();
                self.apu_at = t;
            }
            if !skip {
                self.apu.clock();
            } else {
                // The get/put phase still alternates: DMA waits on it.
                self.apu.put = !self.apu.put;
            }
            self.put = self.apu.put;
            self.apu_reschedule(t);
            self.apu_seen();
        }
        // Turbo, threads: the controllers are handed `&Ppu`.
        if self.strobe.is_some() || self.pad_oe >= 0 {
            self.ppu_join(1);
        }
        if self.put {
            if let Some(out) = self.strobe.take() {
                for pad in self.pads.iter_mut() {
                    pad.set_strobe(out & 1 != 0, &self.ppu);
                }
                if let Some(expansion) = self.expansion.as_mut() {
                    expansion.set_out(out, &self.ppu);
                } else if self.vs.is_some() {
                    self.vs_set_out(out);
                }
            }
        }
        let oe = self.pad_oe;
        if oe >= 0 && (self.oe_per_cycle || !reading || address != 0x4016 + oe as u16) {
            self.pads[oe as usize].clock(&self.ppu);
            if let Some(expansion) = self.expansion.as_mut() {
                expansion.clock(oe as usize, &self.ppu);
            }
            // (Fork: famicom-rust calls the Vs. mainboard's `clock` here when no
            // expansion device is plugged; it does nothing.)
            self.pad_oe = -1;
        }
        t
    }

    /// A cycle's worth of the clock with the 2A03 held in reset: nothing is
    /// on the bus, the PPU and the APU's clock run on (a PlayChoice-10's game
    /// under /GAME RES, supervisor.rs).
    ///
    /// (Fork: cold and out of line, off the console's per-cycle path.)
    #[cold]
    #[inline(never)]
    pub fn idle_cycle(&mut self) {
        let t = self.t + self.cycle_ticks;
        self.t = t;
        self.apu_flush();
        self.apu.clock();
        self.put = self.apu.put;
        self.apu_seen();
        self.ppu.run_to(t);
        self.ppu_seen();
    }

    /// M2 falls: the cartridge's cycle count, then /IRQ and /NMI as the CPU samples them.
    #[inline(always)]
    fn end_cycle(&mut self, frame: &mut Frame) {
        if self.t >= self.late_irq_at {
            self.late_irq_now();
        }
        if self.counts_m2 && !self.late {
            let t = self.t;
            self.ppu.cart.m2(t);
        }
        // Fork: the external line tested before the cartridge's (a call);
        // both are reads without effects, so the order changes nothing.
        // Turbo: a board that says irq_never is not asked (its irq() is false).
        let cart = self.cart_irq
            && if self.cart_due {
                self.cart_irq_seen
            } else {
                self.ppu.cart.irq()
            };
        let irq = self.apu_irq || self.external_irq || cart;
        if irq != self.irq {
            self.irq = irq;
            if irq {
                frame.request_maskable_interrupt();
            } else {
                frame.clear_maskable_interrupt();
            }
        }
        let nmi = self.ppu_nmi;
        if nmi != self.nmi {
            self.nmi = nmi;
            if nmi {
                frame.request_non_maskable_interrupt();
            }
        }
    }

    // -- the CPU's bus -----------------------------------------------------

    #[inline(always)]
    pub fn read_byte(&mut self, address: u16, frame: &mut Frame) -> u8 {
        // Turbo (the CPU's bus): the plain cycle, a read of RAM or of the PRG copy
        // with nothing due. It is what the path below does then: no DMA or abort
        // (so no stall to note; `dma_stalled` is already false), `begin_cycle`'s
        // quiet APU clock counted and the phase flipped, no strobe or output enable
        // pending, `ppu_follow` with the PPU not due (and, threaded, no publish due),
        // the read, `end_cycle`, the bus log; no disk observer (catch-up).
        // (Step 26: all of that is `plain_until`.)
        let t = self.t + self.cycle_ticks;
        if t <= self.plain_until
            && (address < 0x2000 || (address >= 0x8000 && (address as u32) < self.prg_end))
        {
            self.opcode_read = false;
            self.t = t;
            self.apu_pending += 1;
            self.put = !self.put;
            let a = address as usize;
            let value = if address < 0x2000 {
                self.ram[a & 0x7FF]
            } else {
                self.prg_rom[self.prg_pages[(a >> 13) & 3] + (a & 0x1FFF)]
            };
            self.data_bus = value;
            self.internal_bus = value;
            if let Some(log) = self.bus_log.as_mut() {
                log.push(pack_cycle(false, address, value, t));
            }
            return value;
        }
        self.read_byte_general(address, frame)
    }

    /// (Turbo.) The CPU is at an instruction boundary on `pc` after a step that
    /// left `pc` where it was. If that is `JMP pc` (an idle loop: $4C and its
    /// operand `pc`) and every cycle of more iterations of it would take
    /// `read_byte`'s plain path, run those iterations here in bulk, while each
    /// starts before `end`, and return how many. Each is three plain reads (the
    /// opcode, the operand's two bytes) that change nothing but the time: a quiet
    /// APU clock counted and the phase flipped, the data bus, the bus log, and
    /// threaded, the worker's targets published at the cycles the general path
    /// publishes them. Nothing the CPU polls changes inside the stretch: its
    /// requests are clear (`frame`), and the board's lines move only at
    /// `ppu_due`, the end of the APU's quiet window and a register access, so
    /// each iteration's poll sees nothing and the CPU's state stays as one
    /// iteration leaves it (JMP sets only `pc`).
    pub fn idle_jump(&mut self, pc: u16, end: i64, frame: &Frame) -> u64 {
        #[cfg(feature = "ablation")]
        if crate::ablation::SKIP_APU.load(std::sync::atomic::Ordering::Relaxed) {
            return 0;
        }
        if !self.idle_quiet(frame)
            || frame.requests != 0
            || frame.polled.is_some()
            || frame.polled_i.is_some()
            || frame.deferred.is_some()
        {
            return 0;
        }
        let a = pc as usize;
        // The three bytes as the plain path reads them, all in RAM or all in PRG.
        if !(a <= 0x1FFD || (a >= 0x8000 && a as u32 + 2 < self.prg_end)) {
            return 0;
        }
        let read = |board: &Board, a: usize| {
            if a < 0x2000 {
                board.ram[a & 0x7FF]
            } else {
                board.prg_rom[board.prg_pages[(a >> 13) & 3] + (a & 0x1FFF)]
            }
        };
        let (opcode, low, high) = (read(self, a), read(self, a + 1), read(self, a + 2));
        if opcode != 0x4C || u16::from_le_bytes([low, high]) != pc {
            return 0;
        }
        if !self.idle_lines() {
            return 0;
        }
        let ct = self.cycle_ticks;
        // The last cycle a plain read may have.
        let last = self.apu_quiet_until.min(self.ppu_due - 1);
        let mut t = self.t;
        let mut n = 0u64;
        while t < end && t + 3 * ct <= last {
            #[cfg(feature = "threads")]
            if self.threads_on && t + 3 * ct >= self.publish_at {
                for k in 1..=3 {
                    self.apu_pending += 1;
                    self.ppu_publish(t + k * ct);
                }
                self.apu_pending -= 3;
            }
            if let Some(log) = self.bus_log.as_mut() {
                log.push(pack_cycle(false, pc, opcode, t + ct));
                log.push(pack_cycle(false, pc.wrapping_add(1), low, t + 2 * ct));
                log.push(pack_cycle(false, pc.wrapping_add(2), high, t + 3 * ct));
            }
            t += 3 * ct;
            self.apu_pending += 3;
            n += 1;
        }
        if n != 0 {
            self.t = t;
            // Three flips each: one net flip an iteration.
            if n & 1 != 0 {
                self.put = !self.put;
            }
            self.opcode_read = false;
            self.data_bus = high;
            self.internal_bus = high;
        }
        n
    }

    /// Nothing stands between the CPU and plain cycles: no reset, stall, DMA or strobe.
    #[inline(always)]
    fn idle_quiet(&self, frame: &Frame) -> bool {
        !(!self.plain
            || frame.reset_pending
            || frame.halted
            || frame.dma_stalled
            || self.apu_dmc_abort
            || self.apu_dmc_request
            || self.oam_dma_page.is_some()
            || self.strobe.is_some()
            || self.level_moved
            || self.pad_oe >= 0)
    }

    /// `end_cycle` would change nothing: the lines are as the CPU last saw them.
    #[inline(always)]
    fn idle_lines(&self) -> bool {
        let cart = self.cart_irq
            && if self.cart_due {
                self.cart_irq_seen
            } else {
                self.ppu.cart.irq()
            };
        (self.apu_irq || self.external_irq || cart) == self.irq && self.ppu_nmi == self.nmi
    }

    /// (Turbo.) The CPU has just gone once round a loop of `cycles` cycles and is back at
    /// its start with every register as before, the interrupt requests and what is
    /// remembered of them too (an IRQ may stand there masked; one that could be taken
    /// was taken, and wrote), and `marks` has not moved: all it did was
    /// read RAM and the PRG copy. Those bytes change only by its own writes, and it made
    /// none, so the next round reads the same and ends the same, until something outside
    /// the CPU is seen. Run whole rounds in bulk while every cycle of them would be plain
    /// (`idle_jump`'s conditions: before the PPU is due and inside the APU's quiet
    /// window, the lines as last seen) and none would start at or after `end`; return how
    /// many. A round changes only the time, the APU's count and phase and the bus log
    /// (its cycles again, later); the buses hold what the last round left on them.
    #[inline(never)]
    ///
    /// (Step 24.) `polls`: the round read $2002 too, and it gave what it had given
    /// before. Then only rounds that end two before it might give something else
    /// (`Ppu::status_steady_until`), or the next event or the run ends: the next round is
    /// run in full, and leaves the latch's times as the last read does.
    pub(crate) fn idle_loop(&mut self, cycles: i64, end: i64, polls: bool, frame: &Frame) -> u64 {
        #[cfg(feature = "ablation")]
        if crate::ablation::SKIP_APU.load(std::sync::atomic::Ordering::Relaxed) {
            return 0;
        }
        if !self.idle_quiet(frame) || !self.idle_lines() {
            return 0;
        }
        let ct = self.cycle_ticks;
        let round = cycles * ct;
        // The last time a round may end at.
        let mut last = self.apu_quiet_until.min(self.ppu_due - 1).min(end);
        if polls {
            let hand = 2 * (round + 2 * ct);
            // (The APU's window too: a frame or DMC IRQ at its end may leave the loop before
            // its next read of $2002, and the latch's times are then the last read's.)
            let event = self.apu_quiet_until.min(self.ppu_due).min(end);
            last = last.min(event.saturating_sub(hand));
            if last - self.t < round {
                return 0;
            }
            self.ppu_join(4);
            // What the round read may have changed since: an event behind `ppu_due`.
            if (self.ppu.status ^ self.status_seen) & 0xE0 != 0 {
                return 0;
            }
            let steady = self.ppu.status_steady_until();
            last = last.min(steady.saturating_sub(hand));
        }
        // The round's cycles as logged; not there if the log was taken since.
        let logged = match &self.bus_log {
            Some(log) if (log.len() as i64) < cycles => return 0,
            Some(log) => log[log.len() - cycles as usize..].to_vec(),
            None => Vec::new(),
        };
        let mut n = 0i64;
        loop {
            #[allow(unused_mut)] // (threads)
            let mut more = (last - self.t).div_euclid(round);
            if more <= 0 {
                break;
            }
            #[cfg(feature = "threads")]
            if self.threads_on {
                let before = (self.publish_at - 1 - self.t).div_euclid(round);
                if before <= 0 {
                    // A round with a publish in it: at the cycle the general path has it.
                    for k in 1..=cycles {
                        self.apu_pending += 1;
                        self.ppu_publish(self.t + k * ct);
                    }
                    self.apu_pending -= cycles as u32;
                    more = 1;
                } else {
                    more = more.min(before);
                }
            }
            if let Some(log) = self.bus_log.as_mut() {
                for r in 1..=more {
                    let later = ((n + r) * round) as u64;
                    log.extend(logged.iter().map(|c| c + (later << 25)));
                }
            }
            self.t += more * round;
            self.apu_pending += (more * cycles) as u32;
            n += more;
        }
        if (n * cycles) & 1 != 0 {
            self.put = !self.put;
        }
        n as u64
    }

    /// (Turbo, step 26.) The time up to which every cycle that reads RAM or the PRG copy, or
    /// writes RAM on a board that lets it by, is plain: it moves the time, the APU's count
    /// and phase, and the buses, and nothing else is asked for or due. Worked out at the
    /// end of a cycle that was not plain, the only kind that changes what it looks at:
    /// a DMA, an abort, a strobe, an output enable, a stall, the APU's quiet window, the
    /// PPU's next event, the interrupt lines (as the CPU last saw them, so `end_cycle`
    /// does nothing) and, threaded, the next publish.
    #[inline(always)]
    fn plain_from_here(&mut self, frame: &Frame) {
        #[cfg(feature = "ablation")]
        let skip = crate::ablation::SKIP_APU.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(feature = "ablation"))]
        let skip = false;
        self.plain_until = if self.idle_quiet(frame) && self.idle_lines() && !skip {
            let until = self.apu_quiet_until.min(self.ppu_due - 1);
            #[cfg(feature = "threads")]
            let until = if self.threads_on {
                until.min(self.publish_at - 1)
            } else {
                until
            };
            until
        } else {
            i64::MIN
        };
    }

    /// `read_byte` for every cycle that is not plain.
    #[inline(never)]
    fn read_byte_general(&mut self, address: u16, frame: &mut Frame) -> u8 {
        let mut stalled = false;
        if self.apu_dmc_abort {
            self.apu_dmc_abort = false;
            frame.note_stall();
            self.repeat_read(address, frame);
            stalled = true;
        }
        if (self.oam_dma_page.is_some() || self.apu_dmc_request)
            && (!self.halts_on_opcode || self.opcode_read)
        {
            if !stalled {
                frame.note_stall();
            }
            self.dma(address, frame);
            stalled = true;
        }
        if frame.dma_stalled != stalled {
            frame.dma_stalled = stalled;
        }
        // (A cartridge that sees every read must see these.)
        let status = (0x2000..0x4000).contains(&address) && address & 7 == 2 && !self.snoop_reads;
        if stalled
            || !(address < 0x2000
                || (address >= 0x8000 && (address as u32) < self.prg_end)
                || status)
        {
            self.marks = self.marks.wrapping_add(1);
        }
        self.opcode_read = false;
        let t = self.begin_cycle(address, true);
        let value = self.read(address, t);
        if status {
            // $2002 giving what it gave last time, vblank's flag not among it: nothing
            // moved but the time of the latch's upper bits, which the next one sets.
            if value == self.status_seen && value & 0x80 == 0 {
                self.status_polls = self.status_polls.wrapping_add(1);
            } else {
                self.status_seen = value;
                self.marks = self.marks.wrapping_add(1);
            }
        }
        self.internal_bus = value;
        self.end_cycle(frame);
        if let Some(log) = self.bus_log.as_mut() {
            log.push(pack_cycle(false, address, value, t));
        }
        if let Some(mut auto) = self.auto_disk.take() {
            auto.observe(self, false, address, value);
            self.auto_disk = Some(auto);
        }
        self.plain_from_here(frame);
        value
    }

    #[inline]
    pub fn write_byte(&mut self, address: u16, value: u8, frame: &mut Frame) {
        // Turbo (step 26): a plain write of RAM, as the path below does it then: no abort,
        // the quiet clock counted, the PPU not due, the cartridge not told (it lets writes
        // of RAM by, `ram_writes_pass`), the lines as they were.
        let t = self.t + self.cycle_ticks;
        if t <= self.plain_until && address < 0x2000 && self.ram_writes_pass {
            self.marks = self.marks.wrapping_add(1);
            self.t = t;
            self.apu_pending += 1;
            self.put = !self.put;
            self.data_bus = value;
            self.internal_bus = value;
            self.ram[address as usize & 0x7FF] = value;
            if let Some(log) = self.bus_log.as_mut() {
                log.push(pack_cycle(true, address, value, t));
            }
            return;
        }
        self.write_byte_general(address, value, frame)
    }

    fn write_byte_general(&mut self, address: u16, value: u8, frame: &mut Frame) {
        self.apu_dmc_abort = false;
        self.marks = self.marks.wrapping_add(1);
        let t = self.begin_cycle(address, false);
        let early = self.data_bus;
        self.data_bus = value;
        self.internal_bus = value;
        let ppu_register = (0x2000..0x4000).contains(&address);
        // (Step 28: a late board's own registers, and $4014, which it looks for.)
        let low = self.late_low && ((0x4020..0x6000).contains(&address) || address == 0x4014);
        let sync = ppu_register || address >= 0x8000 || low;
        if sync {
            self.ppu_join(if ppu_register { 2 } else { 3 });
        }
        if ppu_register {
            let register = address & 7;
            let access = t + self.ppu_access - self.ppu.write_lead(register);
            self.ppu.run_to(access);
            let phase = self.ppu.time - access;
            // (A frame that began inside this instruction may have ended the run.)
            if register != 7
                || self.ppu.frame >= self.run_frame
                || !self
                    .ppu
                    .write_2007_settled(value, self.ppu_due.min(self.run_end))
            {
                self.ppu.write_register(register, value, Some(early), phase);
            }
        }
        // Turbo: caught up before a register write or a write the cartridge may
        // take as a bank or mirroring change (a passive board's are at
        // $8000-$FFFF), followed otherwise.
        if sync {
            self.ppu.run_to(t);
            self.ppu_rescheduled();
        } else {
            self.ppu_follow(t);
        }
        // (Of a late board the writes that can matter to it.)
        let told = self.late && (address >= 0x8000 || (self.late_low && sync));
        if told {
            if self.route_audio {
                self.apu_flush();
            }
            self.ppu.cart.late_until(t);
        }
        if address < 0x2000 {
            self.ram[address as usize & 0x7FF] = value;
        } else if (0x4000..0x4020).contains(&address) {
            self.write_io(address, value);
        } else if (0x4020..0x8000).contains(&address) && self.vs.is_some() {
            self.vs_write(address, value);
        }
        self.ppu.cart.cpu_write(address, value, t);
        if address >= 0x4020 {
            self.refresh_prg_pages();
        }
        if told {
            self.late_written(t);
        }
        if address >= 0x8000 {
            self.refresh_chr_view();
            if self.cart_due {
                self.cart_irq_seen = self.ppu.cart.irq();
                // The write may have changed what bounds the IRQ (MMC3's latch,
                // reload, enable): the time computed before it is stale
                // (turbo-mmc3-midframe-irq).
                self.ppu_due = self.next_due();
            }
        }
        self.end_cycle(frame);
        if let Some(log) = self.bus_log.as_mut() {
            log.push(pack_cycle(true, address, value, t));
        }
        if let Some(mut auto) = self.auto_disk.take() {
            auto.observe(self, true, address, value);
            self.auto_disk = Some(auto);
        }
        self.plain_from_here(frame);
    }

    /// (Turbo, step 31.) `late_irq_at`, a late board clocked up to the cycle that ended at `done`.
    fn late_irq_from(&mut self, done: i64) {
        self.late_irq_at = if self.late {
            done.saturating_add(self.ppu.cart.late_irq_in().saturating_mul(self.cycle_ticks))
        } else {
            i64::MAX
        };
    }

    /// The cycle that ends now may bring a late board's line up: it is clocked, this cycle
    /// too, as `m2` comes before the line is looked at.
    #[inline(never)]
    fn late_irq_now(&mut self) {
        let t = self.t;
        self.ppu_join(3);
        if self.loud {
            self.apu_flush();
        }
        self.ppu.cart.late_until(t + self.cycle_ticks);
        self.late_irq_from(t);
        self.cart_irq_seen = self.ppu.cart.irq();
        self.ppu_due = self.next_due();
    }

    /// (Turbo, step 28.) After a write a late board has seen: its line, what bounds it, its
    /// sound's level from the next clock on; and one cycle at a time from here, to the end
    /// of the run, if it can no longer run late.
    #[inline(never)]
    fn late_written(&mut self, t: i64) {
        self.late_irq_from(t - self.cycle_ticks);
        self.cart_irq_seen = self.ppu.cart.irq();
        self.ppu_due = self.next_due();
        self.loud = self.route_audio && !self.ppu.cart.silent();
        self.apu_at = t;
        #[cfg(feature = "threads")]
        {
            self.apu_offload = (!self.route_audio || self.late) && !self.loud;
        }
        // (The level from the next cycle's clock on: so that one is not a plain one.)
        self.level_moved = self.route_audio && !self.loud;
        if !self.ppu.cart.late_still() {
            self.end_catch_up_at(t - self.cycle_ticks);
        }
    }

    /// A read at $4020 up that the cartridge answers.
    #[inline(always)]
    fn cart_read(&mut self, address: u16, t: i64) -> u8 {
        // Fork: the address tested first and the Vs. mainboard's answer out
        // of line (`vs_read`), so a home console's cartridge read has one
        // call site and one cheap test.
        let read = if address < 0x8000 && self.vs.is_some() {
            self.vs_read(address, t)
        } else {
            self.ppu.cart.cpu_read(address, t)
        };
        let value = match read {
            None => {
                self.undriven = true;
                self.data_bus
            }
            Some(value) => {
                let value = if value > 0xFF {
                    (value as u8) | (self.data_bus & (value >> 8) as u8)
                } else {
                    value as u8
                };
                self.data_bus = value;
                value
            }
        };
        if self.latches_reads {
            self.ppu.cart.read_data(address, value, t);
        }
        value
    }

    /// The access of one read cycle: decode, drive, update open bus.
    fn read(&mut self, address: u16, t: i64) -> u8 {
        if (0x2000..0x4000).contains(&address) {
            let register = address & 7;
            self.ppu_join(4);
            self.ppu.run_to(t + self.ppu_access);
            let value = self.ppu.read_register(register);
            self.ppu.run_to(t);
            let value = self.ppu.end_read(register, value);
            self.ppu_rescheduled();
            if self.snoop_reads {
                self.ppu.cart.cpu_read(address, t);
            }
            self.data_bus = value;
            return value;
        }
        if self.late_low && ((0x4020..0x6000).contains(&address) || address & 0xFFFE == 0xFFFA) {
            // (Step 28: what the fetches did shows here, and reading may change the line.)
            self.ppu_join(4);
            self.ppu.run_to(t);
            if self.loud {
                self.apu_flush();
            }
            self.ppu.cart.late_until(t);
            let value = self.cart_read(address, t);
            self.ppu_rescheduled();
            return value;
        }
        self.ppu_follow(t);
        // Turbo: a passive board's ROM read from the copy, as base_cpu_read
        // would give it (no latches_reads, no Vs. mainboard on such a run).
        if address >= 0x8000 && (address as u32) < self.prg_end {
            let a = address as usize;
            let value = self.prg_rom[self.prg_pages[(a >> 13) & 3] + (a & 0x1FFF)];
            self.data_bus = value;
            return value;
        }
        if address >= 0x4020 {
            return self.cart_read(address, t);
        }
        if self.snoop_reads {
            self.ppu.cart.cpu_read(address, t);
        }
        let value = if address < 0x2000 {
            self.ram[address as usize & 0x7FF]
        } else if address == 0x4015 {
            self.apu_flush();
            let status = self.apu.read_status();
            let t = self.t;
            self.apu_reschedule(t);
            self.apu_seen();
            return status | (self.internal_bus & 0x20);
        } else if address == 0x4016 || address == 0x4017 {
            // Turbo, threads: the controllers are handed `&Ppu`.
            self.ppu_join(5);
            let port = (address - 0x4016) as usize;
            self.pad_oe = port as i32;
            if port == 1 {
                // Fork: the DualSystem's watchdog (dual.rs) noted here, off
                // read_byte's every cycle. Besides the CPU's own read, only a
                // DMA's repeats of a stalled $4017 read come here, and the
                // CPU's read that ends the stall writes over them before the
                // instruction ends; the watchdog is checked between
                // instructions, so it sees famicom-rust's value.
                if let Some(vs) = self.vs.as_mut() {
                    vs.fed = t;
                }
            }
            (self.data_bus & self.open_lines[port]) | self.port_bits(port)
        } else {
            return self.data_bus;
        };
        self.data_bus = value;
        value
    }

    /// Fork: the Vs. mainboard's OUT lines, out of the cycle's line.
    #[cold]
    #[inline(never)]
    fn vs_set_out(&mut self, out: u8) {
        self.vs
            .as_mut()
            .unwrap()
            .set_out(out, self.ppu.cart.as_mut());
    }

    /// Fork: a write to the Vs. mainboard's $4020-$7FFF, out of line.
    #[cold]
    #[inline(never)]
    fn vs_write(&mut self, address: u16, value: u8) {
        let vs = self.vs.as_mut().unwrap();
        if address < 0x6000 {
            vs.write_coin_counter(value);
        } else {
            vs.write_ram(address, value);
        }
    }

    /// The Vs. mainboard: its RAM at $6000 (open bus when the other side
    /// holds it); below, a read clocks the coin counter with whatever the bus
    /// holds, and a daughterboard's chip may answer (famicom-rust's `read`).
    #[cold]
    #[inline(never)]
    fn vs_read(&mut self, address: u16, t: i64) -> Option<u16> {
        let vs = self.vs.as_mut().unwrap();
        if address >= 0x6000 {
            vs.read_ram(address).map(u16::from)
        } else {
            vs.write_coin_counter(self.data_bus);
            self.ppu.cart.cpu_read(address, t)
        }
    }

    /// D0-D4 of $4016 (port 0) or $4017: the port's device, the expansion's, the microphone.
    fn port_bits(&mut self, port: usize) -> u8 {
        let mut bits = self.pads[port].read(&self.ppu);
        if let Some(expansion) = self.expansion.as_mut() {
            bits |= expansion.read(port, &self.ppu);
        } else if let Some(vs) = self.vs.as_mut() {
            bits |= vs.read(port, self.t);
        }
        if port == 0 && self.microphone && self.has_microphone {
            bits |= 4;
        }
        bits
    }

    fn write_io(&mut self, address: u16, value: u8) {
        if address == 0x4014 {
            self.oam_dma_page = Some(value);
        } else if address == 0x4016 {
            self.strobe = Some(value & 7);
        } else {
            // Turbo: the APU caught up before a register write, and its quiet
            // window taken again after.
            self.apu_flush();
            self.apu.write(address, value);
            let t = self.t;
            self.apu_reschedule(t);
            self.apu_seen();
        }
    }

    // -- DMA ---------------------------------------------------------------

    /// OAM and DMC DMA, run inside the CPU's stalled read of `address`.
    fn dma(&mut self, address: u16, frame: &mut Frame) {
        // Turbo, threads: the DMA's cycles touch the PPU ($2004, the run_to's).
        self.ppu_join(6);
        let page = self.oam_dma_page.take();
        let mut oam_next: u32 = if page.is_some() { 0 } else { 256 };
        let mut oam_value: Option<u8> = None;
        let mut dmc_age: Option<u32> = if self.apu_dmc_request { Some(0) } else { None };
        self.repeat_read(address, frame);
        loop {
            if let Some(age) = dmc_age.as_mut() {
                *age += 1;
            } else if self.apu_dmc_request {
                dmc_age = Some(0);
            }
            if oam_next == 256 && oam_value.is_none() && dmc_age.is_none() {
                return;
            }
            let get = self.put;
            if get && dmc_age.is_some_and(|age| age >= 2) {
                self.apu_flush();
                let dmc_address = self.apu.dmc_address();
                let t = self.begin_cycle(decoded(dmc_address, address), true);
                let value = self.dma_read(dmc_address, address, t);
                self.apu_flush();
                self.apu.dmc_fill(value);
                self.apu_seen();
                self.end_cycle(frame);
                frame.note_stall();
                dmc_age = None;
            } else if get && oam_value.is_none() && oam_next < 256 {
                let source = ((page.unwrap_or(0) as u16) << 8) | oam_next as u16;
                let t = self.begin_cycle(decoded(source, address), true);
                oam_value = Some(self.dma_read(source, address, t));
                self.end_cycle(frame);
                frame.note_stall();
                oam_next += 1;
            } else if !get && oam_value.is_some() {
                let value = oam_value.take().unwrap();
                let t = self.begin_cycle(0x2004, false);
                self.data_bus = value;
                // Turbo, threads: the DMA's own reads publish (ppu_follow), so the
                // worker may be running again: joined before every touch.
                self.ppu_join(7);
                self.ppu.run_to(t + self.ppu_access);
                self.ppu.oam_dma_write(value);
                self.ppu.run_to(t);
                self.ppu_seen();
                self.ppu.cart.cpu_write(0x2004, value, t);
                self.end_cycle(frame);
                frame.note_stall();
            } else {
                self.repeat_read(address, frame);
            }
        }
    }

    /// A DMA unit's read of `address` while the CPU is halted reading `halted`.
    fn dma_read(&mut self, address: u16, halted: u16, t: i64) -> u8 {
        self.undriven = (0x4000..0x4020).contains(&address);
        let external = if self.undriven {
            self.data_bus
        } else {
            self.read(address, t)
        };
        if halted & 0xFFE0 != 0x4000 {
            if (0x4000..0x4020).contains(&address) {
                self.ppu_join(8);
                self.ppu.run_to(t);
                self.ppu_seen();
            }
            return external;
        }
        let register = 0x4000 | (address & 0x1F);
        if register == 0x4015 {
            self.apu_flush();
            let status = self.apu.read_status();
            let t = self.t;
            self.apu_reschedule(t);
            self.apu_seen();
            return status | (external & 0x20);
        }
        if register == 0x4016 || register == 0x4017 {
            let port = (register - 0x4016) as usize;
            self.pad_oe = port as i32;
            let mixed = (external & self.open_lines[port]) | self.port_bits(port);
            self.data_bus = mixed;
            return if self.undriven { mixed } else { external };
        }
        external
    }

    fn repeat_read(&mut self, address: u16, frame: &mut Frame) {
        let t = self.begin_cycle(address, true);
        self.internal_bus = self.read(address, t);
        self.end_cycle(frame);
        frame.note_stall();
    }
}

/// The address the 2A03's register decode sees during a DMA access.
fn decoded(address: u16, halted: u16) -> u16 {
    if halted & 0xFFE0 == 0x4000 {
        0x4000 | (address & 0x1F)
    } else {
        address
    }
}

impl Bus for Board {
    #[inline]
    fn read(&mut self, address: u16, frame: &mut Frame) -> u8 {
        self.read_byte(address, frame)
    }

    #[inline]
    fn write(&mut self, address: u16, value: u8, frame: &mut Frame) {
        self.write_byte(address, value, frame)
    }
}

// -- save states (state.rs) ---------------------------------------------------------

/// The board's own state: what changes as it runs. Its configuration (the
/// machine and the flags derived from it) stays as the system was built.
#[derive(serde::Serialize, serde::Deserialize)]
struct BoardFields {
    #[serde(with = "serde_big_array::BigArray")]
    ram: [u8; 0x800],
    ppu: Vec<u8>,
    apu: Vec<u8>,
    analogue: Vec<u8>,
    cart: Vec<u8>,
    pads: [Vec<u8>; 2],
    expansion: Option<Vec<u8>>,
    microphone: bool,
    t: i64,
    data_bus: u8,
    internal_bus: u8,
    undriven: bool,
    pad_oe: i32,
    oam_dma_page: Option<u8>,
    opcode_read: bool,
    strobe: Option<u8>,
    irq: bool,
    nmi: bool,
}

impl Board {
    /// The board's state (state.rs), the cartridge and devices included.
    pub fn save_state(&self) -> Vec<u8> {
        let fields = BoardFields {
            ram: self.ram,
            ppu: bincode::serialize(&self.ppu).expect("the PPU serializes"),
            apu: bincode::serialize(&self.apu).expect("the APU serializes"),
            analogue: bincode::serialize(&self.analogue).expect("the analogue stage serializes"),
            cart: self.ppu.cart.save_state(),
            pads: [self.pads[0].save_state(), self.pads[1].save_state()],
            // The Vs. mainboard is the reference's `expansion`: saved in its place.
            expansion: match (&self.expansion, &self.vs) {
                (Some(device), _) => Some(device.save_state()),
                (None, Some(vs)) => Some(crate::state::Snapshot::save_state(vs.as_ref())),
                (None, None) => None,
            },
            microphone: self.microphone,
            t: self.t,
            data_bus: self.data_bus,
            internal_bus: self.internal_bus,
            undriven: self.undriven,
            pad_oe: self.pad_oe,
            oam_dma_page: self.oam_dma_page,
            opcode_read: self.opcode_read,
            strobe: self.strobe,
            irq: self.irq,
            nmi: self.nmi,
        };
        bincode::serialize(&fields).expect("the board serializes")
    }

    /// Load a state [`Board::save_state`] wrote, inside `state::load_state`'s
    /// context. The cartridge and devices must be of the types saved.
    ///
    /// All or nothing: on an error the board is as it was. The parts held by
    /// value are decoded into temporaries first; the cartridge and the devices,
    /// trait objects that load in place (each one atomically, [`crate::state::Snapshot`]), go
    /// devices first with their old states kept, the cartridge last, and a failure
    /// puts the devices back.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let fields: BoardFields = bincode::deserialize(data).map_err(|e| e.to_string())?;
        let mut ppu: Ppu = bincode::deserialize(&fields.ppu).map_err(|e| e.to_string())?;
        let apu: Apu = bincode::deserialize(&fields.apu).map_err(|e| e.to_string())?;
        let analogue: AnalogueStage =
            bincode::deserialize(&fields.analogue).map_err(|e| e.to_string())?;
        let plugged = self.expansion.is_some() || self.vs.is_some();
        if fields.expansion.is_some() != plugged {
            return Err("a state with other devices plugged".into());
        }
        let kept_pads = [self.pads[0].save_state(), self.pads[1].save_state()];
        let kept_expansion = self.expansion.as_ref().map(|device| device.save_state());
        let kept_vs = self.vs.clone();
        let loaded = (|| {
            for (pad, saved) in self.pads.iter_mut().zip(&fields.pads) {
                pad.load_state(saved)?;
            }
            if let (Some(device), Some(saved)) = (self.expansion.as_mut(), &fields.expansion) {
                device.load_state(saved)?;
            } else if let (Some(vs), Some(saved)) = (self.vs.as_mut(), &fields.expansion) {
                crate::state::Snapshot::load_state(vs.as_mut(), saved)?;
            }
            // The cartridge stays this system's own object; its state is loaded into it.
            self.ppu.cart.load_state(&fields.cart)
        })();
        if let Err(error) = loaded {
            for (pad, kept) in self.pads.iter_mut().zip(&kept_pads) {
                pad.load_state(kept)
                    .expect("a device takes back its own state");
            }
            if let (Some(device), Some(kept)) = (self.expansion.as_mut(), &kept_expansion) {
                device
                    .load_state(kept)
                    .expect("a device takes back its own state");
            }
            self.vs = kept_vs;
            return Err(error);
        }
        std::mem::swap(&mut ppu.cart, &mut self.ppu.cart);
        self.ppu = ppu;
        self.apu = apu;
        self.apu_seen();
        self.analogue = analogue;
        self.ram = fields.ram;
        self.microphone = fields.microphone;
        self.t = fields.t;
        self.data_bus = fields.data_bus;
        self.internal_bus = fields.internal_bus;
        self.undriven = fields.undriven;
        self.pad_oe = fields.pad_oe;
        self.oam_dma_page = fields.oam_dma_page;
        self.opcode_read = fields.opcode_read;
        self.strobe = fields.strobe;
        self.irq = fields.irq;
        self.nmi = fields.nmi;
        self.ppu_seen();
        Ok(())
    }
}
