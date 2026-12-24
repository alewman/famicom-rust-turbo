// SPDX-License-Identifier: MIT
//! The cartridge connector, as signals: the only thing a mapper knows of the
//! console (`cartridge/connector.py`; the protocol is described there).
//!
//! Differences forced by Rust:
//!
//! - The reference's class attributes (`snoops_cpu_reads`, `counts_m2`, ...)
//!   are methods; `irq` is a method the board samples; "not driven" is
//!   `None`. A CPU read that drives only some data lines returns `driven |
//!   undriven_mask << 8`, as in the reference.
//! - The reference's `audio_out` (the APU, whose `expansion` the chip sets)
//!   becomes [`Cartridge::expansion`], the level the chip last set, which the
//!   board copies to the APU each cycle when the console routes cartridge
//!   audio; [`Cartridge::connect_audio`] tells the chip it is routed.
//! - **Inheritance.** Most of the reference's mappers subclass `Banked`. Here
//!   a mapper holds a [`Banked`] and returns it from [`Cartridge::banked`] and
//!   [`Cartridge::banked_mut`]; every connector method's default then does
//!   what `Banked` does (its `base_*` methods), so a mapper overrides only
//!   what its Python class overrides and calls `self.b.base_*` where the
//!   Python calls `super()`. The hooks a Python base class calls on `self`
//!   that a subclass may override (`battery_ram` and `_restore` from
//!   `restore_battery`) are trait methods too, so the override is seen.
//!   Helpers the Python overrides further down a chain (`map_prg`,
//!   `set_mirroring`) are each mapper's own business, transcribed per class.
//!
//! **The Vs. System** has no connector: its ROM sockets and daughterboards sit
//! on the mainboard, which also hands them the 2A03's OUT2 ([`Cartridge::out`]).
//! The mainboard's own RAM at $6000-$7FFF and its coin counter at $4020-$5FFF
//! are the board's (`vs.rs`), not the cartridge's.

use super::banked::Banked;

/// A full-volume APU square, alone, in the mixer's units.
pub const APU_SQUARE: f64 = 95.88 / (8128.0 / 15.0 + 100.0);

/// Mixer units per step of a chip whose full-volume square is `full_square`
/// steps and sounds `db` dB against a full-volume APU square.
pub fn expansion_gain(db: f64, full_square: i32) -> f64 {
    APU_SQUARE * 10f64.powf(db / 20.0) / full_square as f64
}

#[allow(unused_variables)]
pub trait Cartridge: crate::state::Snapshot {
    /// The `Banked` this mapper is built on, if any.
    fn banked(&self) -> Option<&Banked> {
        None
    }
    fn banked_mut(&mut self) -> Option<&mut Banked> {
        None
    }
    /// The Disk System, for a host that changes its disks (the reference's
    /// `isinstance(cartridge, FDS)`).
    fn fds(&self) -> Option<&super::fds::Fds> {
        None
    }
    fn fds_mut(&mut self) -> Option<&mut super::fds::Fds> {
        None
    }

    // -- what the cartridge asks to see ------------------------------------

    /// Also receive reads of $0000-$401F.
    fn snoops_cpu_reads(&self) -> bool {
        false
    }
    /// Receive `m2(t)` every CPU cycle.
    fn counts_m2(&self) -> bool {
        false
    }
    /// Receive `read_data()` after reads of $4020-$FFFF.
    fn latches_reads(&self) -> bool {
        false
    }
    /// Receive `ppu_address(address, t)` on every ALE.
    fn watches_ppu_address(&self) -> bool {
        false
    }
    /// Has a sound chip: the board may route its sound.
    fn expansion_audio(&self) -> bool {
        false
    }
    /// (Turbo.) Nothing on the PPU side but lookups: `ppu_read`, `ciram_a10` and
    /// `ppu_address` change nothing and do not depend on the time, so the PPU's
    /// fetches may run late (catch-up) as long as it is caught up before any CPU
    /// write at $8000-$FFFF (where this board's banks and mirroring change).
    /// False unless a board is checked and says so; a false board keeps the
    /// inherited per-cycle path.
    fn ppu_passive(&self) -> bool {
        false
    }
    /// (Turbo.) Not passive, but the PPU's fetches may still run late: what they
    /// do to the board (`ppu_address`, `ppu_read`, `ciram_a10`) depends only on the
    /// fetches and their own times, and the CPU side sees it only through `irq()`,
    /// which [`Cartridge::irq_quiet_until`] bounds; banks and mirroring change
    /// only on CPU writes at $8000-$FFFF (the board catches the PPU up before
    /// those). False unless a board is checked and says so.
    fn ppu_deferrable(&self) -> bool {
        false
    }
    /// (Turbo, with `ppu_deferrable`.) A master time before which no PPU fetch
    /// after `now` (the PPU's time) can change `irq()`; `i64::MAX` when none can.
    fn irq_quiet_until(&self, _now: i64) -> i64 {
        i64::MIN
    }
    /// (Turbo, with `ppu_deferrable`.) When only counted rises of PPU A12 can
    /// change `irq()`: how many (the k-th may change it, none before can), and the
    /// shortest time A12 must have been low before a rise for it to count (a rise
    /// after a shorter low is not counted). The PPU, which knows when its fetches
    /// can put A12 high, may then bound `irq_quiet_until` better
    /// (`Ppu::a12_rise_bound`). None unless a board is checked and says so.
    fn irq_a12_rises(&self) -> Option<(i64, i64)> {
        None
    }
    /// (Turbo.) Some(A12's level as the board last saw it) when `ppu_address`
    /// reacts only to a change of A12's level: an address latch with A12 as it
    /// was does nothing (whatever else its address or time), so the PPU need not
    /// make it (`Ppu::a12_level`). None unless a board is checked and says so.
    fn a12_edges_only(&self) -> Option<u8> {
        None
    }
    /// (Turbo.) `irq()` is false for good: the board has no IRQ source, so the
    /// board need not ask every cycle. False unless a board is checked and says so.
    fn irq_never(&self) -> bool {
        false
    }
    /// (Turbo.) A board whose CPU reads at $8000-$FFFF are its PRG ROM through
    /// four 8 KiB pages and nothing else (no read hook, ROM never written): the
    /// ROM and the pages' offsets now. None unless a board is checked and says so.
    fn prg_rom_pages(&self) -> Option<(&[u8], [usize; 4])> {
        None
    }
    /// (Turbo.) A passive board's PPU side as a view the PPU reads without the
    /// cartridge object ([`crate::cartridge::banked::ChrView`]). None unless a
    /// board is checked and says so.
    fn chr_view(&self) -> Option<crate::cartridge::banked::ChrView> {
        None
    }

    // -- the CPU side ------------------------------------------------------

    fn cpu_read(&mut self, address: u16, t: i64) -> Option<u16> {
        self.banked_mut().and_then(|b| b.base_cpu_read(address, t))
    }
    fn cpu_write(&mut self, address: u16, value: u8, t: i64) {
        if let Some(b) = self.banked_mut() {
            b.base_cpu_write(address, value, t);
        }
    }
    // (Turbo, step 28: a late board, the MMC5.) Its PPU side looks at the CPU's clock too, and
    // the CPU sees what the fetches did in registers at $4020-$5FFF. Its fetches may still run
    // late if (1) it is told each fetch's time (`ppu_time`), (2) the board brings the PPU, then
    // the board's own clock (`late_until`), up to every access at $2000-$5FFF, $8000 up (writes)
    // or $FFFA-$FFFB (reads), and (3) `irq_quiet_until` bounds its IRQ.
    /// A run begins, the cycle that ended at `now` the last one clocked; false: not now, one
    /// cycle at a time (what `expansion` gives would move by itself, say).
    fn late_begin(&mut self, _now: i64) -> bool {
        false
    }
    /// Every CPU cycle before the one that ends at `t` is over.
    fn late_until(&mut self, _t: i64) {}
    /// (Step 31.) How many more cycles to clock, from the last one clocked, until `irq` may
    /// come on by itself: 1, the next; `i64::MAX`, never as things stand.
    fn late_irq_in(&self) -> i64 {
        i64::MAX
    }
    /// Whether its registers are at $4020-$5FFF too, it looks for $4014 and the read of the
    /// NMI vector, and wants the fetches' times: the MMC5. Else only writes at $8000 up count.
    fn late_low(&self) -> bool {
        false
    }
    /// Whether a sound chip gives one level whatever its clocks, until the next write.
    fn silent(&self) -> bool {
        false
    }
    /// (Step 33.) `late_until` for the sound alone, the PPU perhaps still behind.
    fn sound_until(&mut self, t: i64) {
        self.late_until(t);
    }
    /// After `sound_until(t)`: how many clocks of the APU from the cycle that ends at `t`, up
    /// to `most`, get the level `expansion` gives now. The cartridge is clocked for all of
    /// them but the last, whose clock may move it.
    fn sound_run(&mut self, _t: i64, _most: u32) -> u32 {
        1
    }
    /// Whether, after an access, the rest may still run late.
    fn late_still(&self) -> bool {
        true
    }
    /// The cycle that ended at `done` is over, and late running with it: the fields as if
    /// `m2` had been called every cycle.
    fn late_end(&mut self, _done: i64) {}
    /// The fetch (or $2007 access) that comes next: a time in the CPU cycle its dot runs in,
    /// after that cycle's start and not after its end (the PPU runs a dot when the time
    /// before it is still short of the cycle's end: so the dot's own, less a dot, plus one).
    fn ppu_time(&mut self, _t: i64) {}
    /// The same for a $2007 write below $2000, which reads nothing.
    fn ppu_time_of_write(&mut self, t: i64) {
        self.ppu_time(t);
    }
    /// (Step 29.) Whether the next `fetches` rendering fetches, whole tiles of the
    /// background or whole sprite slots (`sprites`) of a line whose address is `v`, are plain
    /// look-ups: then the view that makes them. The first one's time was told; after them
    /// comes `late_fetched` in place of telling the rest one by one.
    fn late_view(
        &self,
        _sprites: bool,
        _v: u16,
        _fetches: i64,
    ) -> Option<crate::cartridge::banked::ChrView> {
        None
    }
    /// Those fetches were made, the last one of `address`, at `t` (as `ppu_time` has it); the
    /// last tile's or slot's first one was of the nametable's place `v`.
    fn late_fetched(&mut self, _fetches: i64, _address: u16, _t: i64, _v: u16) {}
    /// (Step 32.) A view good until a fetch of tile $FD's or $FE's upper pattern plane, which
    /// may switch the banks (`ppu_read`): the MMC2 and MMC4. The PPU makes that fetch's call
    /// after it, and asks for the view again.
    fn latch_view(&self) -> Option<crate::cartridge::banked::ChrView> {
        None
    }
    /// All of PRG ROM, for a board whose windows may hold something else at power-on.
    fn prg_rom_all(&self) -> Option<&[u8]> {
        None
    }

    /// (Turbo.) `cpu_write` at an address below $2000 does nothing here, not even note its
    /// time (MMC1 does): the board need not call it. False unless a board is checked.
    fn ram_writes_pass(&self) -> bool {
        false
    }
    fn read_data(&mut self, address: u16, value: u8, t: i64) {}
    fn m2_gap(&mut self, t: i64) {}
    fn m2(&mut self, t: i64) {}
    /// The 2A03's OUT2-0 as they change: no cartridge connector carries
    /// them; the Vs. System's mainboard wires OUT2 to its ROM sockets
    /// (mapper 99's bank select).
    fn out(&mut self, value: u8) {}

    // -- the PPU side ------------------------------------------------------

    fn ppu_address(&mut self, address: u16, t: i64) {}
    fn ciram_a10(&mut self, address: u16) -> Option<u8> {
        self.banked().and_then(|b| b.base_ciram_a10(address))
    }
    fn ppu_read(&mut self, address: u16, t: i64) -> Option<u8> {
        self.banked().and_then(|b| b.base_ppu_read(address, t))
    }
    fn ppu_write(&mut self, address: u16, value: u8, t: i64) {
        if let Some(b) = self.banked_mut() {
            b.base_ppu_write(address, value, t);
        }
    }

    // -- outputs the board samples -----------------------------------------

    /// /IRQ, wired-OR on the board: true asserts it.
    fn irq(&self) -> bool {
        false
    }
    /// The sound chip's level, in the APU mixer's units (0 when silent).
    fn expansion(&self) -> f64 {
        0.0
    }
    /// The board connected the chip's output (the reference's `audio_out = apu`).
    fn connect_audio(&mut self) {}

    /// The battery-backed memory to persist, if any.
    fn battery_ram(&self) -> Option<Vec<u8>> {
        self.banked().and_then(|b| b.base_battery_ram())
    }
    /// The inverse of `battery_ram`, for data of its length (`Banked._restore`).
    fn restore(&mut self, data: &[u8]) {
        if let Some(b) = self.banked_mut() {
            b.prg_ram.copy_from_slice(data);
        }
    }
    /// Put back what `battery_ram` returned on an earlier run; false (and
    /// nothing changed) if this cartridge keeps no such memory.
    fn restore_battery(&mut self, data: &[u8]) -> bool {
        match self.battery_ram() {
            Some(saved) if saved.len() == data.len() && self.banked().is_some() => {
                self.restore(data);
                true
            }
            _ => false,
        }
    }
}

/// A cartridge with nothing in it (the connector's defaults).
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Empty;

impl Cartridge for Empty {}

/// Forward the two `banked` accessors to a field (`impl Cartridge` bodies).
#[macro_export]
macro_rules! banked_field {
    ($($field:tt)+) => {
        fn banked(&self) -> Option<&$crate::cartridge::Banked> {
            Some(&self.$($field)+)
        }
        fn banked_mut(&mut self) -> Option<&mut $crate::cartridge::Banked> {
            Some(&mut self.$($field)+)
        }
    };
}

/// (Turbo, step 27.) `banked_field!`, and what a board may say when nothing in it is its
/// own but `cpu_write`, and that only at $8000-$FFFF (below, `base_cpu_write` or nothing):
/// its PPU side is `Banked`'s look-ups, its ROM is read through `Banked`'s windows, it has
/// no IRQ, and a write of RAM passes it by. Each board that uses it was read for that.
#[macro_export]
macro_rules! passive_board {
    ($($field:tt)+) => {
        $crate::banked_field!($($field)+);
        fn ram_writes_pass(&self) -> bool {
            true
        }
        fn ppu_passive(&self) -> bool {
            true
        }
        fn irq_never(&self) -> bool {
            true
        }
        fn prg_rom_pages(&self) -> Option<(&[u8], [usize; 4])> {
            Some((&self.$($field)+.prg, self.$($field)+.prg_offsets))
        }
        fn chr_view(&self) -> Option<$crate::cartridge::banked::ChrView> {
            Some(self.$($field)+.chr_view())
        }
    };
}

/// (Turbo, step 30.) `passive_board!` for a board with a clock of its own on M2 (an IRQ
/// counter, a sound chip): that is CPU side, its PPU side is look-ups all the same. The
/// cycles are not plain ones (`Cartridge::counts_m2`), but the PPU may run late.
#[macro_export]
macro_rules! passive_clocked_board {
    ($($field:tt)+) => {
        $crate::banked_field!($($field)+);
        $crate::passive_clocked_sides!($($field)+);
    };
}

/// The same without `banked_field!`.
#[macro_export]
macro_rules! passive_clocked_sides {
    ($($field:tt)+) => {
        fn ram_writes_pass(&self) -> bool {
            true
        }
        fn ppu_passive(&self) -> bool {
            true
        }
        fn prg_rom_pages(&self) -> Option<(&[u8], [usize; 4])> {
            Some((&self.$($field)+.prg, self.$($field)+.prg_offsets))
        }
        fn chr_view(&self) -> Option<$crate::cartridge::banked::ChrView> {
            Some(self.$($field)+.chr_view())
        }
    };
}

/// (Turbo, step 31.) A `passive_clocked_board!` whose `m2` looks at nothing but its own
/// counters may be clocked late, all the cycles at once: before the next write at $8000 up,
/// and before its IRQ (`late_irq_in`, which the board gives itself).
#[macro_export]
macro_rules! late_clock {
    ($($field:tt)+) => {
        fn late_begin(&mut self, now: i64) -> bool {
            self.$($field)+.clocked = now;
            true
        }
        fn late_until(&mut self, t: i64) {
            let ticks = self.$($field)+.cpu_cycle_ticks;
            while self.$($field)+.clocked < t - ticks {
                self.$($field)+.clocked += ticks;
                let now = self.$($field)+.clocked;
                self.m2(now);
            }
        }
        fn sound_run(&mut self, _t: i64, most: u32) -> u32 {
            let ticks = self.$($field)+.cpu_cycle_ticks;
            let level = self.expansion().to_bits();
            for clocks in 1..most {
                self.$($field)+.clocked += ticks;
                let now = self.$($field)+.clocked;
                self.m2(now);
                if self.expansion().to_bits() != level {
                    return clocks;
                }
            }
            most
        }
        fn late_end(&mut self, done: i64) {
            let ticks = self.$($field)+.cpu_cycle_ticks;
            self.late_until(done + ticks);
        }
        fn irq_quiet_until(&self, _now: i64) -> i64 {
            i64::MAX
        }
    };
}
