// SPDX-License-Identifier: MIT
//! The RP2C02 picture processor, dot by dot, every fetch on its bus (`ppu.py`;
//! its module notes give the schedule and the sources).
//!
//! Differences forced by Rust: the reference schedules register effects as
//! closures; here they are [`Event`]s, kept in the same order (a stable sort
//! by due time). The PPU owns the cartridge, since every one of its bus
//! accesses goes through the connector; the board reaches it as `ppu.cart`.
//! The set of leaking lanes is a bit mask.

use crate::cartridge::Cartridge;
use crate::machine::Timing;

/// Dots after the access before a register write's effect (`ppu.DELAYS`).
pub const DELAY_2006_COPY: i64 = 2;
pub const DELAY_2007_WRITE: i64 = 3;
pub const DELAY_2007_INCREMENT: i64 = 4;
pub const DELAY_2007_READ_ALE: i64 = 2;
pub const DELAY_2003_DELAYED: i64 = 3;
pub const DELAY_2004_REFRESH: i64 = 3;

pub const DOTS: i32 = 341;
pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 240;
pub const BORDER: u16 = 0x0F;
const COPY_WRAPPED: u8 = 4;
pub const OAMADDR_LEAD_TICKS: i64 = 8;
pub const VBL: u8 = 0x80;
pub const SPRITE0: u8 = 0x40;
pub const OVERFLOW: u8 = 0x20;
const BEHIND: u8 = 0x20;
const IS_SPRITE0: u8 = 0x40;

/// A byte's bits mirrored.
pub const REVERSE: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = (i as u8).reverse_bits();
        i += 1;
    }
    table
};

/// A register effect that lands some dots after the access.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Event {
    WakeUp,
    TurnOff,
    LatchMux(u8, u8),
    SetOverflow,
    Read2007Ale,
    Complete2007Read,
    CopyT,
    Write2007(u8),
    Increment2007,
    SetOamAddr(u8),
    WriteOamRefreshing(u8),
}

/// (Turbo.) A byte's bit 7 - p moved to bit 4p, for p = 0..8 (`tile_plain`).
const SPREAD: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut b = 0;
    while b < 256 {
        let mut p = 0;
        while p < 8 {
            table[b] |= (((b >> (7 - p)) & 1) as u32) << (4 * p);
            p += 1;
        }
        b += 1;
    }
    table
};

/// `time.div_euclid(ticks)`. (Turbo, step 19: the ARM11 divides in software, and 64 bits
/// cost it several times what 32 do; nearly every time here is under a frame.)
#[inline(always)]
fn whole_dots(time: i64, ticks: i64) -> i64 {
    if (0..=u32::MAX as i64).contains(&time) {
        (time as u32 / ticks as u32) as i64
    } else {
        time.div_euclid(ticks)
    }
}

/// A sprite FIFO lane: pattern low, pattern high, attribute, X counter, and
/// the time the lane starts drawing.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Lane {
    pub lo: u8,
    pub hi: u8,
    pub attr: u8,
    pub x: u8,
    pub zero: i64,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Ppu {
    #[serde(skip, default = "crate::state::live_timing")]
    pub timing: Timing,
    #[serde(skip, default = "crate::state::empty_cart")]
    pub cart: Box<dyn Cartridge>,
    /// (Turbo.) While Some, the rendering fetches read the cartridge's PPU side
    /// through this view instead of the cartridge object (a passive board in a
    /// catch-up run; the board keeps it current). Not state: a cache.
    #[serde(skip)]
    pub chr_view: Option<crate::cartridge::banked::ChrView>,
    /// (Turbo, step 16.) While Some, A12's level as the cartridge last saw it, for
    /// a board whose address latches act only on a change of it
    /// (`Cartridge::a12_edges_only`): `ale` skips those at that level. Set by the
    /// board for a catch-up run (all latches go through `ale` meanwhile). Not
    /// state: a cache.
    #[serde(skip)]
    pub a12_level: Option<u8>,
    /// (Turbo, step 28.) The cartridge is told the time of each fetch and $2007 access
    /// (`Cartridge::ppu_time`): a late board's run. Not state.
    #[serde(skip)]
    pub tell_time: bool,
    /// (Turbo, step 32.) The cartridge lends a view up to the next latching tile
    /// (`Cartridge::latch_view`). Not state.
    #[serde(skip)]
    pub latching: bool,
    pub prerender_line: i32,
    pub dot_ticks: i64,
    #[serde(with = "serde_big_array::BigArray")]
    pub ciram: [u8; 0x800],
    pub palette: [u8; 0x20],
    #[serde(with = "serde_big_array::BigArray")]
    pub oam: [u8; 0x100],
    pub oam2: [u8; 32],
    /// The picture: 240 rows of 256 9-bit values.
    pub picture: Vec<u16>,
    /// The next dot runs at master tick `time`.
    pub time: i64,
    pub line: i32,
    pub dot: i32,
    nt_340_time: i64,
    pub frame: u64,
    watch: bool,
    pub latch_decay_ticks: i64,
    latch_times: [i64; 8],
    events: Vec<(i64, Event)>,
    read_in_flight_until: i64,
    oam_corrupt: Option<usize>,
    refill_from_fetch: bool,
    octal: Option<u16>,
    bus_data: u8,
    last_pixel: i64,
    last_value: u8,
    last_pixel_time: i64,
    prev_pixel: i64,
    prev_value: u8,
    prev_pixel_time: i64,
    // power()
    pub status: u8,
    pub oam_addr: u8,
    pub v: u16,
    pub nt_latch: u8,
    pub at_byte: u8,
    pub at_latch: u8,
    pub lo_latch: u8,
    pub hi_latch: u8,
    pub bg_lo: u16,
    pub bg_hi: u16,
    pub at_lo: u16,
    pub at_hi: u16,
    pub oam_bus: u8,
    oam2_index: usize,
    oam2_fetch: usize,
    fetch_y: u8,
    copying: u8,
    eval_hold: i32,
    step_from: u8,
    eval_done: bool,
    sprite_count: usize,
    sprite0_next: bool,
    sprite0_line: bool,
    fetch_tile: u8,
    fetch_attr: u8,
    garbage: u16,
    oam2_frozen: bool,
    lanes: [Lane; 8],
    plan: [usize; 8],
    zh: bool,
    leaking: u8,
    #[serde(with = "serde_big_array::BigArray")]
    pub sprite_line: [u8; WIDTH],
    vbl_suppress: bool,
    skip_sample: u8,
    // reset()
    pub ctrl: u8,
    pub mask: u8,
    mux: u8,
    on: bool,
    target: bool,
    waking: bool,
    dark: bool,
    fading: u8,
    reload_pending: bool,
    pub t: u16,
    pub x: u8,
    pub w: u8,
    pub buffer: u8,
    pub latch: u8,
    pub resetting: bool,
    pub nmi: bool,
}

impl Ppu {
    pub fn new(timing: Timing, cart: Box<dyn Cartridge>, latch_decay_seconds: f64) -> Ppu {
        let watch = cart.watches_ppu_address();
        let mut ppu = Ppu {
            prerender_line: timing.lines - 1,
            dot_ticks: timing.dot_divider,
            latch_decay_ticks: (latch_decay_seconds * timing.master_hz) as i64,
            timing,
            cart,
            chr_view: None,
            a12_level: None,
            tell_time: false,
            latching: false,
            ciram: [0; 0x800],
            palette: [0; 0x20],
            oam: [0; 0x100],
            oam2: [0xFF; 32],
            picture: vec![0; WIDTH * HEIGHT],
            time: 0,
            line: 0,
            dot: 0,
            nt_340_time: -1,
            frame: 0,
            watch,
            latch_times: [0; 8],
            events: Vec::new(),
            read_in_flight_until: -1,
            oam_corrupt: None,
            refill_from_fetch: false,
            octal: None,
            bus_data: 0,
            last_pixel: -1,
            last_value: 0,
            last_pixel_time: -1,
            prev_pixel: -1,
            prev_value: 0,
            prev_pixel_time: -1,
            status: 0,
            oam_addr: 0,
            v: 0,
            nt_latch: 0,
            at_byte: 0,
            at_latch: 0,
            lo_latch: 0,
            hi_latch: 0,
            bg_lo: 0,
            bg_hi: 0,
            at_lo: 0,
            at_hi: 0,
            oam_bus: 0xFF,
            oam2_index: 0,
            oam2_fetch: 0,
            fetch_y: 0,
            copying: 0,
            eval_hold: -1,
            step_from: 0,
            eval_done: false,
            sprite_count: 0,
            sprite0_next: false,
            sprite0_line: false,
            fetch_tile: 0xFF,
            fetch_attr: 0xFF,
            garbage: 0x2000,
            oam2_frozen: false,
            lanes: [Lane::default(); 8],
            plan: [WIDTH; 8],
            zh: false,
            leaking: 0,
            sprite_line: [0; WIDTH],
            vbl_suppress: false,
            skip_sample: 0,
            ctrl: 0,
            mask: 0,
            mux: 0,
            on: false,
            target: false,
            waking: false,
            dark: false,
            fading: 0,
            reload_pending: false,
            t: 0,
            x: 0,
            w: 0,
            buffer: 0,
            latch: 0,
            resetting: true,
            nmi: false,
        };
        ppu.power();
        ppu
    }

    // -- power and reset ---------------------------------------------------

    pub fn power(&mut self) {
        self.status = OVERFLOW;
        self.oam_addr = 0;
        self.v = 0;
        self.nt_latch = 0;
        self.at_byte = 0;
        self.at_latch = 0;
        self.lo_latch = 0;
        self.hi_latch = 0;
        self.bg_lo = 0;
        self.bg_hi = 0;
        self.at_lo = 0;
        self.at_hi = 0;
        self.oam_bus = 0xFF;
        self.oam2_index = 0;
        self.oam2_fetch = 0;
        self.fetch_y = 0;
        self.copying = 0;
        self.eval_hold = -1;
        self.step_from = 0;
        self.eval_done = false;
        self.sprite_count = 0;
        self.sprite0_next = false;
        self.sprite0_line = false;
        self.fetch_tile = 0xFF;
        self.fetch_attr = 0xFF;
        self.garbage = 0x2000;
        self.oam2_frozen = false;
        self.lanes = [Lane::default(); 8];
        self.plan = [WIDTH; 8];
        self.zh = false;
        self.leaking = 0;
        self.sprite_line = [0; WIDTH];
        self.vbl_suppress = false;
        self.skip_sample = 0;
        self.reset();
    }

    /// The reset line: PPUCTRL, PPUMASK, t, x, w and the buffer clear; v does not.
    pub fn reset(&mut self) {
        self.ctrl = 0;
        self.mask = 0;
        self.mux = 0;
        self.on = false;
        self.target = false;
        self.waking = false;
        self.dark = false;
        self.fading = 0;
        self.reload_pending = false;
        self.t = 0;
        self.x = 0;
        self.w = 0;
        self.buffer = 0;
        self.latch = 0;
        self.resetting = true;
        self.nmi = false;
    }

    // -- the clock ---------------------------------------------------------

    /// Run every dot that begins before master tick `time`.
    /// (Turbo.) A time before which running the PPU changes nothing the board
    /// samples between register accesses: its NMI output (set at the vblank line's
    /// dot 1, cleared at the pre-render line's dot 1), its frame count (at line 0,
    /// dot 0) and the next delayed register effect. A lower bound: a board that
    /// catches the PPU up by this time sees each of them on the cycle it would
    /// have running the PPU every cycle. Early is only slower; late would be a
    /// bug. The odd frame's skipped dot is allowed for by one dot, and one more
    /// dot is kept in hand.
    pub fn next_due(&self) -> i64 {
        let frame_dots = self.timing.lines as i64 * DOTS as i64;
        let here = self.line as i64 * DOTS as i64 + self.dot as i64;
        let mut due = i64::MAX;
        for (line, dot) in [
            (self.timing.vblank_line, 1),
            (self.prerender_line, 1),
            (0, 0),
        ] {
            let mut ahead = line as i64 * DOTS as i64 + dot - here;
            if ahead <= 0 {
                ahead += frame_dots;
            }
            // The k-th dot from here runs in run_to(t) once t > time + (k - 1) ticks.
            due = due.min(self.time + (ahead - 3) * self.dot_ticks);
        }
        if let Some(&(at, _)) = self.events.first() {
            due = due.min(at - 2 * self.dot_ticks);
        }
        due
    }

    /// Turbo (step 15): a time before which the `rises`-th counted rise of A12 from
    /// now cannot come, if a rise counts only after A12 was low at least
    /// `min_low` ticks (`Cartridge::irq_a12_rises`) and nothing reaches the PPU
    /// meanwhile; `i64::MIN` (no bound) unless it is in the one arrangement this
    /// knows. That is rendering on and settled (no event pending, no wake, fade,
    /// darkness or OAM corruption, no octal address) and the background's patterns
    /// at $0000, with 8x8 sprites' at $1000 or 8x16 sprites. Then every fetch and
    /// address latch has A12 low but the sprite pattern ones, phases 4-7 of the 8
    /// slots at dots 257-320 of a rendering line (lines 0-239 and the pre-render
    /// line), and so no counted rise comes before such a window's dot 261. Inside
    /// the window, between two slots whose patterns both have A12 high, it is low
    /// for 4 dots, too short to count when 4 dots are under `min_low`: with 8x8
    /// sprites every slot's is high ($1000), so a window holds at most one counted
    /// rise; with 8x16 a slot's tile picks the table, and a counted rise after the
    /// first needs a whole slot low before it, so at most 4 (slots 0, 2, 4, 6). The
    /// k-th counted rise is then no earlier than dot 261 of window (k - 1) / that
    /// from the first whose dot 261 is still to run; the time is reckoned as
    /// `next_due` does (a dot in hand, one for each odd frame's skipped dot, plus
    /// one more frame's). The window under way still counts until slot 7's second
    /// latch: A12 may have been low until now with 8x8 sprites too.
    pub fn a12_rise_bound(&self, rises: i64, min_low: i64) -> i64 {
        const RISE: i64 = 261;
        // Slot 7's second pattern latch: the last a window's counted rise can be at
        // (its first is at dot 317; $2000 may move the patterns to $1000 between).
        const LAST: i64 = 319;
        if rises < 1
            || !self.events.is_empty()
            || self.octal.is_some()
            || !self.on
            || self.waking
            || self.fading != 0
            || self.dark
            || self.oam_corrupt.is_some()
            || 4 * self.dot_ticks >= min_low
        {
            return i64::MIN;
        }
        let per_window = match self.ctrl & 0x38 {
            0x08 => 1,
            0x20 | 0x28 => 4,
            _ => return i64::MIN,
        };
        let height = HEIGHT as i64;
        let windows = height + 1; // lines 0-239 and the pre-render line
        let prerender = self.prerender_line as i64;
        let lines = self.timing.lines as i64;
        let (line, dot) = (self.line as i64, self.dot as i64);
        // The first window (counted 0-239 for those lines, 240 the pre-render
        // line, 241 the next frame's line 0) that may still hold a counted rise:
        // the first whose dot 261 is still to run, or the one under way until slot
        // 7's second latch (dot 319) has run, its rises taken as all still to come:
        // with 8x8 sprites too, whose one counted rise need not have been at dot
        // 261 when A12 was low until now (sprites' patterns moved to $1000, or
        // rendering turned on, inside the window: turbo-mmc3-window-switch and
        // turbo-mmc3-window-wake). (Its dot 261 is then past: a bound before now,
        // so the PPU is caught up at once.)
        let open = dot < LAST;
        let first = if line < height {
            if dot < RISE || open {
                line
            } else {
                line + 1
            }
        } else if line < prerender || dot < RISE || open {
            height
        } else {
            windows
        };
        let k = first + (rises - 1) / per_window;
        let (frames, index) = (k / windows, k % windows);
        let target = if index < height { index } else { prerender };
        let ahead_lines = frames * lines + target - line;
        let skips = (line + ahead_lines) / lines + 1;
        let ahead = ahead_lines * DOTS as i64 + RISE - dot - skips;
        self.time + (ahead - 3) * self.dot_ticks
    }

    /// (Turbo, step 24.) A time before which reads of $2002 cannot change what they
    /// give, if nothing else reaches the PPU and its next event (`next_due`: vblank set
    /// and cleared, the frame's start) is still to come; `i64::MAX` when only that ends
    /// it, no later than now when it is not known. What can change is:
    ///
    /// - sprite 0's hit, on a line whose lane 0 holds sprite 0. That line's flag is known
    ///   from dot 257 of the line before; for later lines, evaluation from OAM address 0
    ///   finds sprite 0 on line k just when k is in its range, and k + 1 shows it;
    /// - overflow, set during a line's evaluation after 8 sprites were found on it, so
    ///   not on a line with fewer than 8 in range (all of OAM is met in steps of 4);
    /// - the low five bits, the latch's, when one of them has decayed.
    ///
    /// OAM and the sprite height only change by writes. Only known with rendering settled
    /// (or off, when neither flag moves, an OAM corruption that waits for it to start
    /// included) and with no evaluation under way: at dots 0-64,
    /// or from 257 on, the OAM address 0, as the sprite fetches leave it.
    pub fn status_steady_until(&self) -> i64 {
        let now = self.time;
        if !self.events.is_empty()
            || self.waking
            || self.fading != 0
            || self.dark
            || (self.on && self.oam_corrupt.is_some())
            || self.on != (self.mask & 0x18 != 0)
        {
            return now;
        }
        let mut until = i64::MAX;
        for (bit, &time) in self.latch_times[..5].iter().enumerate() {
            if (self.latch >> bit) & 1 != 0 {
                until = until.min(time + self.latch_decay_ticks);
            }
        }
        if !self.on || self.line as usize >= HEIGHT {
            return until;
        }
        let (hit, over) = (self.status & SPRITE0 != 0, self.status & OVERFLOW != 0);
        if hit && over {
            return until;
        }
        if (65..257).contains(&self.dot) || self.oam_addr != 0 || (!hit && self.sprite0_line) {
            return now;
        }
        // The next line to be evaluated, and the last line's end.
        let first = if self.dot <= 64 {
            self.line
        } else {
            self.line + 1
        };
        let height = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        let mut end = HEIGHT as i32;
        let sprite0 = self.oam[0] as i32;
        if !hit && first < sprite0 + height {
            end = end.min(first.max(sprite0) + 1);
        }
        let start_of =
            |line: i32| now + ((line - self.line) * DOTS - self.dot - 2) as i64 * self.dot_ticks;
        if !over && end > first {
            // Sprites that come and go on each line from `first`.
            let mut change = [0i8; HEIGHT + 17];
            for y in self.oam.iter().step_by(4).map(|&y| y as i32) {
                if y < end && y + height > first {
                    change[y.max(first) as usize] += 1;
                    change[(y + height) as usize] -= 1;
                }
            }
            let mut there = 0;
            for line in first..end {
                there += change[line as usize];
                if there >= 8 {
                    end = line;
                    break;
                }
            }
        }
        until.min(start_of(end))
    }

    pub fn run_to(&mut self, time: i64) {
        let ticks = self.dot_ticks;
        #[cfg(feature = "ppu-ticks")]
        let (began, began_time) = (crate::ticks::now(), self.time);
        while self.time < time {
            let dot = self.dot;
            let line = self.line;
            // Fork: step's pixel dot here, when no register effect is due
            // before its work.
            if self.pixel_dot_ready(line, dot + 1)
                && self
                    .events
                    .first()
                    .is_none_or(|&(due, _)| due > self.time + ticks)
            {
                // Turbo (step 3a): the run of pixel dots up to `time`, the next
                // delayed effect and dot 256, in one loop (`pixel_span`).
                let mut dots = whole_dots(time - self.time + ticks - 1, ticks);
                if let Some(&(due, _)) = self.events.first() {
                    dots = dots.min(whole_dots(due - self.time - 1, ticks));
                }
                let last = (dot as i64 + dots).min(WIDTH as i64) as i32;
                #[cfg(feature = "ppu-ticks")]
                let t0 = crate::ticks::now();
                self.pixel_span(line, dot + 1, last);
                #[cfg(feature = "ppu-ticks")]
                crate::ticks::add(
                    crate::ticks::PIXEL,
                    crate::ticks::now() - t0,
                    (last - dot) as u64,
                );
                continue;
            }
            if self.sprite_dot_ready(line, dot + 1)
                && self
                    .events
                    .first()
                    .is_none_or(|&(due, _)| due > self.time + ticks)
            {
                // Turbo (step 7): the run of the line's dots after 257 up to `time`,
                // the next delayed effect and dot 340 (`sprite_span`).
                let mut dots = whole_dots(time - self.time + ticks - 1, ticks);
                if let Some(&(due, _)) = self.events.first() {
                    dots = dots.min(whole_dots(due - self.time - 1, ticks));
                }
                let last = (dot as i64 + dots).min(DOTS as i64 - 1) as i32;
                #[cfg(feature = "ppu-ticks")]
                let t0 = crate::ticks::now();
                self.sprite_span(line, dot + 1, last);
                #[cfg(feature = "ppu-ticks")]
                crate::ticks::add(
                    crate::ticks::SPRITE,
                    crate::ticks::now() - t0,
                    (last - dot) as u64,
                );
                continue;
            }
            if (1..DOTS - 4).contains(&dot)
                && (!(self.on || self.mask & 0x18 != 0 || self.fading != 0)
                    || (self.timing.vblank_line - 1 <= line && line < self.prerender_line))
            {
                let mut dots =
                    whole_dots(time - self.time + ticks - 1, ticks).min((DOTS - 4 - dot) as i64);
                if let Some(&(due, _)) = self.events.first() {
                    dots = dots.min(whole_dots(due - self.time, ticks) - 1);
                    if dots <= 0 {
                        self.step();
                        continue;
                    }
                }
                let dots32 = dots as i32;
                #[cfg(feature = "ppu-ticks")]
                let t0 = crate::ticks::now();
                if (line as usize) < HEIGHT {
                    self.fill_backdrop(line, dot + 1, dot + dots32);
                } else if let Some(refresh) = self.timing.oam_refresh {
                    if refresh.0 <= line && line <= refresh.1 {
                        let steps = (dot + dots32) / 2 - dot / 2;
                        self.oam_addr = self.oam_addr.wrapping_add(steps as u8);
                    }
                }
                self.dot = dot + dots32;
                self.time += dots * ticks;
                #[cfg(feature = "ppu-ticks")]
                crate::ticks::add(crate::ticks::BULK, crate::ticks::now() - t0, dots as u64);
                continue;
            }
            #[cfg(feature = "ppu-ticks")]
            crate::ticks::add(crate::ticks::STEP, 0, 1);
            self.step();
        }
        #[cfg(feature = "ppu-ticks")]
        crate::ticks::add(
            crate::ticks::ALL,
            crate::ticks::now() - began,
            ((self.time - began_time) / ticks).max(0) as u64,
        );
    }

    fn backdrop_index(&self) -> usize {
        let v = self.v & 0x3FFF;
        if v >= 0x3F00 {
            palette_index(v)
        } else {
            0
        }
    }

    /// The pixels of dots `first`-`last` with rendering off.
    fn fill_backdrop(&mut self, line: i32, first: i32, last: i32) {
        let first = first.max(2);
        let last = last.min(WIDTH as i32 + 1);
        if first > last {
            return;
        }
        let raw = self.palette[self.backdrop_index()];
        let mut value = raw as u16;
        if self.mask & 0x01 != 0 {
            value &= 0x30;
        }
        value |= ((self.mask & 0xE0) as u16) << 1;
        let base = line as i64 * WIDTH as i64 - 2;
        for index in base + first as i64..=base + last as i64 {
            self.picture[index as usize] = value;
        }
        let last_time = self.time + (last - self.dot) as i64 * self.dot_ticks;
        if last > first {
            self.prev_pixel = base + last as i64 - 1;
            self.prev_value = raw;
            self.prev_pixel_time = last_time - self.dot_ticks;
        } else {
            self.prev_pixel = self.last_pixel;
            self.prev_value = self.last_value;
            self.prev_pixel_time = self.last_pixel_time;
        }
        self.last_pixel = base + last as i64;
        self.last_value = raw;
        self.last_pixel_time = last_time;
    }

    /// Run `event` before the work of the `dots`-th dot after the next.
    fn schedule(&mut self, dots: i64, event: Event) {
        let due = self.time + (dots + 1) * self.dot_ticks;
        // Appended then stably sorted by due time, as the reference does.
        let at = self.events.partition_point(|&(d, _)| d <= due);
        self.events.insert(at, (due, event));
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::WakeUp => self.wake_up(),
            Event::TurnOff => self.turn_off(),
            Event::LatchMux(bits, value) => self.latch_mux(bits, value),
            Event::SetOverflow => self.status |= OVERFLOW,
            Event::Read2007Ale => self.read_2007_ale(),
            Event::Complete2007Read => self.complete_2007_read(),
            Event::CopyT => self.copy_t(),
            Event::Write2007(value) => {
                let v = self.v & 0x3FFF;
                self.write_2007(v, value);
            }
            Event::Increment2007 => self.increment_after_2007(),
            Event::SetOamAddr(value) => self.oam_addr = value,
            Event::WriteOamRefreshing(value) => self.write_oam_refreshing(value),
        }
    }

    /// Advance one dot and do its work.
    fn step(&mut self) {
        self.time += self.dot_ticks;
        while let Some(&(due, event)) = self.events.first() {
            if due > self.time {
                break;
            }
            self.events.remove(0);
            self.apply(event);
        }
        let mut dot = self.dot + 1;
        let mut line = self.line;
        let rendering = self.on;
        // Fork: the common dot, a visible line's pixel dot (2-256) with
        // rendering on and settled (`pixel_dot`).
        if self.pixel_dot_ready(line, dot) {
            self.dot = dot;
            self.pixel_dot(line, dot);
            return;
        }
        if dot == DOTS {
            line = self.next_line(line);
            self.dot = 0;
            self.line_start(line, false);
            return self.dot_work(line, 0, rendering);
        } else if dot == DOTS - 1
            && line == self.prerender_line
            && self.frame & 1 != 0
            && self.skip_sample != 0
            && self.timing.odd_frame_skip
        {
            self.render(line, dot);
            dot = 0;
            line = self.next_line(line);
            self.dot = dot;
            self.line_start(line, true);
            return;
        }
        self.dot = dot;
        self.dot_work(line, dot, rendering);
    }

    /// Fork: whether `dot` of `line` is a pixel dot (2-256) of a visible
    /// line with rendering on and settled, on which dot_work would do just
    /// what `pixel_dot` does: dot is neither 1 nor DOTS - 3, nor the line's
    /// end; no wake, fade, OAM corruption, darkness or OAM refresh
    /// (`render`'s dot >= 2 arm). The fading and OAM-corruption tests are
    /// guards: `fading` is only set with `on` cleared, and a corruption is
    /// spent before a visible line's pixel dot (scripts/seeded_faults.py).
    #[inline(always)]
    fn pixel_dot_ready(&self, line: i32, dot: i32) -> bool {
        (2..=WIDTH as i32).contains(&dot)
            && (line as usize) < HEIGHT
            && self.on
            && !self.waking
            && self.fading == 0
            && !self.dark
            && self.oam_corrupt.is_none()
            // Turbo: a refresh (PAL's, lines 265-310) only stops the pixel dot
            // on its own lines; on a visible line dot_work's refresh test is
            // false, and the fork's test (`is_none()`) left every PAL dot to
            // the general path.
            && self
                .timing
                .oam_refresh
                .is_none_or(|(first, last)| line < first || line > last)
    }

    /// Turbo (step 7): whether `dot` of `line` is one of a visible line's dots
    /// 257-340 with rendering on and settled, on which `step` would only do
    /// `render`'s work (and `dot_work`'s skip sample at DOTS - 3): the same
    /// conditions as `pixel_dot_ready` (no wake, fade, darkness, OAM corruption
    /// or refresh line; `dot_work`'s other tests are for dots 1 and 1-256; the
    /// line's end is left to `step`, which wraps it).
    #[inline(always)]
    fn sprite_dot_ready(&self, line: i32, dot: i32) -> bool {
        (257..DOTS).contains(&dot)
            && (line as usize) < HEIGHT
            && self.on
            && !self.waking
            && self.fading == 0
            && !self.dark
            && self.oam_corrupt.is_none()
            && self
                .timing
                .oam_refresh
                .is_none_or(|(first, last)| line < first || line > last)
    }

    /// Turbo (step 7): dots `first..=last` (257-340) of a visible line, each as
    /// `step` would do it there (`sprite_dot_ready`): its time, the skip sample
    /// at DOTS - 3, `render`. No delayed effect is due inside (`run_to`) and these
    /// dots schedule none; nothing inside changes what was tested.
    fn sprite_span(&mut self, line: i32, first: i32, last: i32) {
        let ticks = self.dot_ticks;
        let mut dot = first;
        while dot <= last {
            // Turbo (step 14): a whole slot after the first (dots 265-320), at once.
            if dot > 257 && dot <= 313 && (dot - 257) & 7 == 0 && dot + 7 <= last {
                // (Step 29: with a view a late board lends, for all the slots there are.)
                let fetches = 4 * ((last.min(320) - dot + 1) >> 3) as i64;
                if self.tell_time && self.borrow_view(true, fetches, self.time + 2 * ticks) {
                    for _ in 0..fetches / 4 {
                        self.sprite_slot(line, dot);
                        dot += 8;
                    }
                    let pattern = self.sprite_pattern(line, self.fetch_y) | 8;
                    self.return_view(fetches, pattern, self.time, false);
                    continue;
                }
                if self.latching && self.octal.is_none() && !self.refill_from_fetch {
                    self.chr_view = self.cart.latch_view();
                    self.sprite_slot(line, dot);
                    self.chr_view = None;
                    self.latching_fetch(self.sprite_pattern(line, self.fetch_y) | 8, self.time);
                } else {
                    self.sprite_slot(line, dot);
                }
                dot += 8;
                continue;
            }
            // Turbo (step 21): slot 0 after its first dot, which does more; and the
            // next line's first two tiles after theirs, which has the first latch.
            if dot == 258 && last >= 264 && self.slot_through_view() {
                self.slot_fetches(line, 0, self.time);
                self.dot = 264;
                dot = 265;
                continue;
            }
            if dot == 322
                && last >= 336
                && self.fetches_through_view()
                && (!self.watch || self.a12_level.is_some())
            {
                if self.watch {
                    // (The first tile's nametable latch was at dot 321.)
                    let (start, high) = (self.time, self.ctrl & 0x10 != 0);
                    self.time = start + 4 * ticks;
                    self.ale(if high { 0x1000 } else { 0 });
                    self.latches_of_a_tile(start + 8 * ticks, high);
                    self.time = start;
                }
                self.first_tiles();
                dot = 337;
                continue;
            }
            if dot == 322
                && last >= 336
                && self.tell_time
                && self.octal.is_none()
                && !self.refill_from_fetch
                && self.borrow_view(false, 8, self.time + ticks)
            {
                self.first_tiles();
                self.return_view(8, self.bg_pattern(self.v) | 8, self.time, true);
                dot = 337;
                continue;
            }
            self.time += ticks;
            self.dot = dot;
            if dot == DOTS - 3 {
                self.skip_sample = self.mask & 0x18;
            }
            self.render(line, dot);
            dot += 1;
        }
    }

    /// Turbo (step 14): the 8 dots of sprite slot `(first - 257) / 8` (1-7) of a
    /// visible line, `first` its phase 0, as `sprite_span` would do them one by
    /// one: each dot clears the OAM address and runs `sprite_fetch`. Nothing in
    /// these dots changes `v`, `oam2_frozen`, `ctrl` or `watch`, so they are read
    /// once; the cartridge sees each address latch and fetch at its own dot's time,
    /// in order. Leaves `time` and `dot` at the slot's last dot.
    fn sprite_slot(&mut self, line: i32, first: i32) {
        let ticks = self.dot_ticks;
        let start = self.time;
        let at = |phase: i64| start + (phase + 1) * ticks;
        let slot = ((first - 257) >> 3) as usize;
        if self.slot_through_view() {
            self.time = at(0);
            self.oam_addr = 0;
            if !self.oam2_frozen {
                self.oam2_fetch += 1;
            }
            self.fetch_y = self.oam2[self.oam2_fetch & 31];
            self.garbage = 0x2000 | (self.v & 0x0FFF);
            if self.watch {
                let g = self.garbage;
                self.ale(g);
            }
            self.slot_fetches(line, slot, at(0));
            self.dot = first + 7;
            return;
        }
        let watch = self.watch;
        let advance = if self.oam2_frozen { 0 } else { 1 };
        let v = self.v;
        self.oam_addr = 0;
        // Phase 0: secondary OAM's Y; the garbage nametable address.
        self.oam2_fetch += advance;
        self.fetch_y = self.oam2[self.oam2_fetch & 31];
        self.garbage = 0x2000 | (v & 0x0FFF);
        if watch {
            self.time = at(0);
            let g = self.garbage;
            self.ale(g);
        }
        // Phase 1: the tile; the garbage nametable fetch.
        self.oam2_fetch += advance;
        self.fetch_tile = self.oam2[self.oam2_fetch & 31];
        self.time = at(1);
        let a = (0x2000 | (v & 0x0F00)) | (self.garbage & 0xFF);
        self.nt_latch = self.fetch(a);
        // Phase 2: the attributes.
        self.oam2_fetch += advance;
        let attr = self.oam2[self.oam2_fetch & 31];
        self.fetch_attr = attr;
        self.lanes[slot].attr = attr;
        if watch {
            self.time = at(2);
            self.ale(0x2000 | (v & 0x0FFF));
        }
        // Phase 3: X; the second garbage fetch.
        self.oam2_fetch += advance;
        let x = self.oam2[self.oam2_fetch & 31];
        self.time = at(3);
        self.fetch(0x2000 | (v & 0x0FFF));
        let now = self.time;
        let lane = &mut self.lanes[slot];
        lane.x = x;
        // As sprite_fetch; here never true (line_start set `zero` by dot 255 of
        // this line), which is why a seeded fault in it passes the gate.
        if lane.zero > now {
            lane.zero = now + x as i64 * ticks;
        }
        // Phases 4-7: the pattern bytes.
        let pattern = self.sprite_pattern(line, self.fetch_y);
        if watch {
            self.time = at(4);
            self.ale(pattern);
        }
        self.time = at(5);
        let lo = self.fetch(pattern);
        self.lanes[slot].lo = self.lane_bits(slot, true, line, self.fetch_y, lo);
        if watch {
            self.time = at(6);
            self.ale(pattern | 8);
        }
        self.time = at(7);
        let hi = self.fetch(pattern | 8);
        self.lanes[slot].hi = self.lane_bits(slot, true, line, self.fetch_y, hi);
        // From phase 3 on, the bus holds secondary OAM at the (now still) index.
        self.oam_bus = self.oam2[self.oam2_fetch & 31];
        self.dot = first + 7;
    }

    /// (Turbo, step 21.) Whether rendering's fetches are plain look-ups now: through the
    /// view, the nametables in CIRAM, no octal address or buffer refill waiting for the
    /// next one (both come only from register accesses).
    #[inline(always)]
    fn fetches_through_view(&self) -> bool {
        self.octal.is_none()
            && !self.refill_from_fetch
            && self
                .chr_view
                .as_ref()
                .is_some_and(|view| view.two_nametables())
    }

    /// (Turbo, step 21.) Whether `slot_fetches` may do a sprite slot: and nobody watches
    /// the address latches, or only for A12's changes.
    #[inline(always)]
    fn slot_through_view(&self) -> bool {
        self.fetches_through_view() && (!self.watch || self.a12_level.is_some())
    }

    /// (Turbo, step 21.) Phases 1-7 of sprite slot `slot` of a visible line, as
    /// `sprite_fetch` does them (see `sprite_slot`), phase 0 done at `start`. Of the four
    /// fetches only the first is seen again but in what the last leaves (the bus); of
    /// the address latches, those of phases 2 and 6 have A12 as the ones before them,
    /// and only its change counts here. Leaves `time` at phase 7.
    #[inline(always)]
    fn slot_fetches(&mut self, line: i32, slot: usize, start: i64) {
        let Some(view) = self.chr_view else {
            unreachable!("slot_through_view tested it");
        };
        let ticks = self.dot_ticks;
        let v = self.v;
        self.oam_addr = 0;
        let advance = if self.oam2_frozen { 0 } else { 1 };
        let index = self.oam2_fetch;
        self.fetch_tile = self.oam2[(index + advance) & 31];
        let garbage = (0x2000 | (v & 0x0F00)) | (self.garbage & 0xFF);
        let a10 = view.ciram_a10(garbage).unwrap_or(0) as usize;
        self.nt_latch = view.nametable(&self.ciram, a10 << 10, garbage as usize & 0x3FF);
        let attr = self.oam2[(index + 2 * advance) & 31];
        self.fetch_attr = attr;
        self.oam2_fetch = index + 3 * advance;
        let x = self.oam2[self.oam2_fetch & 31];
        let pattern = self.sprite_pattern(line, self.fetch_y);
        if self.watch {
            self.time = start + 4 * ticks;
            self.ale(pattern);
        }
        let (mut lo, mut hi) = view.pattern_pair(pattern);
        self.bus_data = hi;
        if slot >= self.sprite_count {
            (lo, hi) = (0, 0);
        } else if attr & 0x40 != 0 {
            (lo, hi) = (REVERSE[lo as usize], REVERSE[hi as usize]);
        }
        let lane = &mut self.lanes[slot];
        let now = start + 3 * ticks;
        if lane.zero > now {
            lane.zero = now + x as i64 * ticks;
        }
        (lane.x, lane.attr, lane.lo, lane.hi) = (x, attr, lo, hi);
        self.oam_bus = x;
        self.time = start + 7 * ticks;
    }

    /// (Turbo, step 21.) Dots 322-336 of a visible line, as `render` does them one by
    /// one: the next line's first two tiles, the first one's address latched at dot 321.
    /// The shifters shift 7 times, once more at dot 329 and take the first tile's latches
    /// there, then 7 times more: S becomes R << 7, R = ((S << 8) & 0xFF00) | L, with 1s
    /// or the attribute's bits shifted in below. All the address latches have A12 low,
    /// as the one before them (the caller tested it).
    fn first_tiles(&mut self) {
        let Some(view) = self.chr_view else {
            unreachable!("the caller tested it");
        };
        for tile in 0..2 {
            if tile == 1 {
                let fill = |set: bool| if set { 0xFFu16 } else { 0 };
                let at = self.at_latch;
                let (alo, ahi) = (fill(at & 1 != 0), fill(at & 2 != 0));
                let shifted =
                    |s: u16, latch: u16, low: u16| (((s << 8) | latch) << 7) | (low & 0x7F);
                self.bg_lo = shifted(self.bg_lo, self.lo_latch as u16, 0);
                self.bg_hi = shifted(self.bg_hi, self.hi_latch as u16, 0x7F);
                self.at_lo = shifted(self.at_lo, alo, alo);
                self.at_hi = shifted(self.at_hi, ahi, ahi);
            }
            let v = self.v;
            let page = (view.ciram_a10(0x2000 | (v & 0x0FFF)).unwrap_or(0) as usize) << 10;
            let patterns = (((self.ctrl & 0x10) as u16) << 8) | (v >> 12);
            (self.nt_latch, self.at_byte, self.lo_latch, self.hi_latch) = if view.plain() {
                view.tile::<true>(&self.ciram, page, v, patterns)
            } else {
                view.tile_of_any_view(&self.ciram, page, v, patterns)
            };
            self.at_latch = (self.at_byte >> (((v >> 4) & 4) | (v & 2))) & 3;
            self.v = if v & 0x1F == 31 {
                (v & !0x1F) ^ 0x0400
            } else {
                v + 1
            };
        }
        self.bus_data = self.hi_latch;
        self.oam_bus = self.oam2[self.oam2_fetch & 31];
        self.time += 15 * self.dot_ticks;
        self.dot = 336;
    }

    /// Fork: dot_work's work on a dot `pixel_dot_ready` passed.
    #[inline(always)]
    fn pixel_dot(&mut self, line: i32, dot: i32) {
        if self.mask & 0x18 != 0 {
            self.evaluate(line, dot);
        }
        self.pixel(line, (dot - 2) as usize);
        self.shift();
        if dot == 63 || dot == 255 {
            self.oam2_frozen = false;
        }
        self.background_fetch(dot);
        if dot == WIDTH as i32 {
            self.increment_y();
        }
    }

    /// Turbo (step 3a): pixel dots `first..=last` of a visible line, each as
    /// `step` then `pixel_dot` would do it, in one loop: `run_to` checked that
    /// `pixel_dot_ready` holds for the first, and nothing inside can change what
    /// it tests (no register access reaches the PPU mid-span; a delayed effect
    /// due inside is applied on its dot, as `step` does: the only one that can
    /// arise is sprite overflow, which `evaluate` schedules). The pixels are
    /// drawn directly and `set_pixel`'s records of the last two are written once
    /// at the end, as `fill_backdrop` does.
    ///
    /// Turbo (step 4, the PPU's batching): in two passes. Sprite evaluation and the
    /// background and pixels touch disjoint state: evaluation has OAM, secondary
    /// OAM, the OAM address and bus, its own counters and the overflow event it
    /// schedules; the other has the background latches, shifters, `v`, the PPU bus
    /// and the picture. They share only `status`, where each just sets its own bit
    /// (overflow, sprite 0), and the `oam2_frozen` clears at dots 63 and 255, kept in
    /// evaluation's order. So evaluation runs over the whole span first, then the
    /// pixels, a tile (8 dots) at a time where a whole one is inside: its 8 pixels
    /// from the shifters, then its four fetches. The fetches only write the latches,
    /// which reach the shifters at the next tile's reload; `at_latch`, which every
    /// shift reads, is written by the tile's last fetch after its last shift.
    fn pixel_span(&mut self, line: i32, first: i32, last: i32) {
        let ticks = self.dot_ticks;
        let start = self.time;
        // The time of `dot`'s work.
        let at = |dot: i32| start + (dot - first + 1) as i64 * ticks;
        if self.mask & 0x18 != 0 {
            self.evaluate_span(line, first, last, start);
        } else if (first..=last).contains(&63) || (first..=last).contains(&255) {
            self.oam2_frozen = false;
        }
        let base = line as usize * WIDTH;
        let emphasis = ((self.mask & 0xE0) as u16) << 1;
        let grey: u16 = if self.mask & 0x01 != 0 { 0x30 } else { 0xFF };
        // A background index's palette value (`tile_plain`): no pattern bit, entry 0.
        let mut table = [0u8; 16];
        for (index, entry) in table.iter_mut().enumerate() {
            *entry = self.palette[if index & 3 == 0 { 0 } else { index }];
        }
        #[cfg(feature = "ablation")]
        let skip = crate::ablation::SKIP_PIXELS.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(feature = "ablation"))]
        let skip = false;
        let (mut before, mut newest) = (
            (self.last_pixel, self.last_value, self.last_pixel_time),
            (self.last_pixel, self.last_value, self.last_pixel_time),
        );
        // (Turbo, step 18.) Whether `tiles_run` may take whole tiles: the test the arm
        // with the view makes below, for the whole span (nothing in it changes these).
        #[cfg(feature = "ablation")]
        let runs_off = crate::ablation::NO_TILE_PLAIN.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(feature = "ablation"))]
        let runs_off = false;
        let plain = !skip && !runs_off && self.octal.is_none() && !self.refill_from_fetch;
        let runs = plain
            && (!self.watch || self.a12_level.is_some())
            && self
                .chr_view
                .as_ref()
                .is_some_and(|view| view.two_nametables());
        // (Step 32.) The background's patterns at $1000 on a board that watches A12's level
        // (MMC3): each tile takes it down with its nametable's latch and up with its
        // pattern's, 4 dots later. A rise so soon after a fall is not counted, so after the
        // first tile's only the last fall matters, for when the next may be: those of the
        // first and of the last tile are made.
        let high = self.watch && self.ctrl & 0x10 != 0;
        // A board on which A12 is up from before a run with patterns at $0000 has it down
        // from the first latch on.
        // (Step 29.) A late board may lend a view for them; asked again at each tile until
        // it does.
        let lends = self.tell_time && !skip && self.octal.is_none() && !self.refill_from_fetch;
        let mut dot = first;
        while dot <= last {
            // Whole tiles, the first right of the left column: as many as there are.
            let tiles = (dot - 1) & 7 == 0 && dot >= 17 && dot + 7 <= last;
            let fetches = 4 * ((last - dot + 1) >> 3) as i64;
            let lent = tiles && lends && self.borrow_view(false, fetches, at(dot + 1));
            let latch = tiles && plain && self.latching;
            if latch {
                self.chr_view = self.cart.latch_view();
            }
            if tiles && (runs || lent || latch) {
                if self.watch {
                    self.latches_of_a_tile(at(dot), high);
                }
                // (Step 37: the loop twice, for a view of CIRAM and the windows and for others.)
                let (next, ends) = if self.chr_view.as_ref().is_some_and(|view| view.plain()) {
                    self.tiles_run::<true>(base, dot, last, &table, grey, emphasis)
                } else {
                    self.tiles_run_of_any_view(base, dot, last, &table, grey, emphasis)
                };
                if self.watch && next - dot > 8 {
                    self.latches_of_a_tile(at(next - 8), high);
                }
                if lent {
                    // (`v` has moved along the row; the row of the pattern is the same.)
                    self.return_view(fetches, self.bg_pattern(self.v) | 8, at(next - 1), true);
                }
                if latch {
                    self.chr_view = None;
                    self.latching_fetch(self.bg_pattern(self.v) | 8, at(next - 1));
                }
                let x = (next - 3) as usize;
                before = ((base + x - 1) as i64, ends.0, at(next - 2));
                newest = ((base + x) as i64, ends.1, at(next - 1));
                dot = next;
                if dot > WIDTH as i32 {
                    self.increment_y();
                }
                continue;
            }
            // A whole tile: its first dot is a reload (phase 0, dot 9 on).
            if (dot - 1) & 7 == 0 && dot >= 9 && dot + 7 <= last && !skip {
                let x0 = (dot - 2) as usize;
                #[cfg(feature = "ablation")]
                let plain_off =
                    crate::ablation::NO_TILE_PLAIN.load(std::sync::atomic::Ordering::Relaxed);
                #[cfg(not(feature = "ablation"))]
                let plain_off = false;
                let values = if !plain_off
                    && x0 >= 8
                    && self.sprite_line[x0..x0 + 8].iter().all(|&s| s == 0)
                {
                    self.tile_plain(&table)
                } else {
                    self.tile_pixels(x0)
                };
                let row = &mut self.picture[base + x0..base + x0 + 8];
                for (out, &value) in row.iter_mut().zip(values.iter()) {
                    *out = (value as u16 & grey) | emphasis;
                }
                before = ((base + x0 + 6) as i64, values[6], at(dot + 6));
                newest = ((base + x0 + 7) as i64, values[7], at(dot + 7));
                let v = self.v;
                match &self.chr_view {
                    // The four fetches through the view, as `fetch` makes them when
                    // no octal address or buffer refill is pending (both come only
                    // from register accesses, never mid-span, and the first fetch
                    // spends them): CIRAM for the nametable and attribute bytes,
                    // the two pattern bytes from one window. (Turbo, step 16:
                    // also for a board that watches A12 only for its changes,
                    // `a12_level`, when it is low and the background's patterns
                    // are at $0000: the four latches all have A12 low, so none
                    // would do anything.)
                    Some(view)
                        if view.two_nametables()
                            && (!self.watch
                                || (self.a12_level == Some(0) && self.ctrl & 0x10 == 0))
                            && self.octal.is_none()
                            && !self.refill_from_fetch =>
                    {
                        let ciram = &self.ciram;
                        let byte = |address: u16| {
                            let a10 = view.ciram_a10(address).unwrap_or(0) as usize;
                            view.nametable(ciram, a10 << 10, address as usize & 0x3FF)
                        };
                        self.nt_latch = byte(0x2000 | (v & 0x0FFF));
                        self.at_byte = byte(Self::attribute_address(v));
                        (self.lo_latch, self.hi_latch) = view.pattern_pair(self.bg_pattern(v));
                        self.bus_data = self.hi_latch;
                    }
                    // Through the cartridge, each fetch at its dot's time and, for a
                    // board that watches the PPU's address (`watch`: MMC3's A12),
                    // each address latch on the dot before (background_fetch's
                    // phases 0, 2, 4, 6), in background_fetch's order: the
                    // cartridge sees what the dots would show it. The tile's pixels
                    // and shifts, done first, never touch the cartridge.
                    _ => {
                        let watch = self.watch;
                        if watch {
                            self.time = at(dot);
                            self.ale(0x2000 | (v & 0x0FFF));
                        }
                        self.time = at(dot + 1);
                        self.nt_latch = self.fetch(0x2000 | (v & 0x0FFF));
                        if watch {
                            self.time = at(dot + 2);
                            self.ale(Self::attribute_address(v));
                        }
                        self.time = at(dot + 3);
                        self.at_byte = self.fetch(Self::attribute_address(v));
                        let pattern = self.bg_pattern(v);
                        if watch {
                            self.time = at(dot + 4);
                            self.ale(pattern);
                        }
                        self.time = at(dot + 5);
                        self.lo_latch = self.fetch(pattern);
                        if watch {
                            self.time = at(dot + 6);
                            self.ale(pattern | 8);
                        }
                        self.time = at(dot + 7);
                        self.hi_latch = self.fetch(pattern | 8);
                    }
                }
                self.at_latch = (self.at_byte >> (((v >> 4) & 4) | (v & 2))) & 3;
                self.v = if v & 0x1F == 31 {
                    (v & !0x1F) ^ 0x0400
                } else {
                    v + 1
                };
                if dot + 7 == WIDTH as i32 {
                    self.increment_y();
                }
                dot += 8;
                continue;
            }
            self.time = at(dot);
            let x = (dot - 2) as usize;
            let value = if skip { 0 } else { self.pixel_value(x) };
            if !skip {
                self.picture[base + x] = (value as u16 & grey) | emphasis;
            }
            before = newest;
            newest = ((base + x) as i64, value, self.time);
            self.shift();
            self.background_fetch(dot);
            if dot == WIDTH as i32 {
                self.increment_y();
            }
            dot += 1;
        }
        self.time = at(last);
        self.dot = last;
        (self.prev_pixel, self.prev_value, self.prev_pixel_time) = before;
        (self.last_pixel, self.last_value, self.last_pixel_time) = newest;
    }

    /// (Turbo, step 32.) A tile's address latches at their times, `t` the first one's, for a
    /// board that looks at A12's level only: down with the nametable's, and up with the
    /// pattern's if `high`.
    #[inline(always)]
    fn latches_of_a_tile(&mut self, t: i64, high: bool) {
        let now = self.time;
        self.time = t;
        self.ale(0x2000);
        if high {
            self.time = t + 4 * self.dot_ticks;
            self.ale(0x1000);
        }
        self.time = now;
    }

    /// (Turbo, step 32.) `address` was fetched through a `latch_view`, at `t`: if it is a
    /// latching tile's upper plane, the board is told.
    #[inline(always)]
    fn latching_fetch(&mut self, address: u16, t: i64) {
        if matches!(address & 0x0FF0, 0x0FD0 | 0x0FE0) {
            self.cart.ppu_read(address, t);
        }
    }

    /// (Turbo, step 29.) A late board's view (`Cartridge::late_view`) in `chr_view` for the
    /// next `fetches`, the first at `t`; false, and only the time told, if it lends none.
    /// `return_view` ends it.
    #[inline(always)]
    fn borrow_view(&mut self, sprites: bool, fetches: i64, t: i64) -> bool {
        self.cart.ppu_time(t - self.dot_ticks + 1);
        self.chr_view = self.cart.late_view(sprites, self.v, fetches);
        self.chr_view.is_some()
    }

    #[inline(always)]
    fn return_view(&mut self, fetches: i64, last: u16, t: i64, tiles: bool) {
        self.chr_view = None;
        // The place of the last tile (`v` is past it), or of the slots' garbage fetches.
        let v = match self.v {
            v if !tiles => v,
            v if v & 0x1F == 0 => (v ^ 0x0400) | 0x1F,
            v => v - 1,
        };
        self.cart
            .late_fetched(fetches, last, t - self.dot_ticks + 1, v);
    }

    /// (Step 37.) `tiles_run` for a view that is not plain: apart, so that the loop most games
    /// run in keeps its place in the CPU's small instruction cache.
    #[cold]
    #[inline(never)]
    fn tiles_run_of_any_view(
        &mut self,
        base: usize,
        dot: i32,
        last: i32,
        table: &[u8; 16],
        grey: u16,
        emphasis: u16,
    ) -> (i32, (u8, u8)) {
        self.tiles_run::<false>(base, dot, last, table, grey, emphasis)
    }

    /// (Turbo, step 18.) The whole tiles from `dot` (a reload, 17 or later) to `last` in
    /// `pixel_span`, or (`latching`) to the first one whose fetches may switch the banks, that one
    /// too, each as its tile arm does it with `tile_plain` or `tile_pixels` and
    /// the fetches through the view (`runs` there tested what that needs), with the
    /// latches, the shifters and `v` in locals between tiles. Returns the dot after them
    /// and the last two pixels' palette values; the caller steps `v` down a line at 256.
    ///
    /// The shifters as tiles: `tile_pixels` shows that the 8 pixels are bits 16 - x to
    /// 9 - x of W = ((S << 1) & 0x1FF00) | L, L the latched byte and S what the tile
    /// before left, S = ((S' << 1) & 0xFF00 | L') << 7 with 1s or its attribute shifted
    /// in below. So W is one bit of the tile before the last, then L' whole, then L:
    /// with each tile's planes spread to one nibble a pixel (`SPREAD`, pixel 0 lowest),
    /// the pixels are 8 nibbles out of three words in a row, from the last one of the
    /// oldest (x = 0) or from nibble x - 1 of the middle one.
    #[inline(never)]
    fn tiles_run<const PLAIN: bool>(
        &mut self,
        base: usize,
        dot: i32,
        last: i32,
        table: &[u8; 16],
        grey: u16,
        emphasis: u16,
    ) -> (i32, (u8, u8)) {
        /// An attribute's two bits in each nibble's upper half; and as the two planes'
        /// bytes, above the pattern's two.
        const NIBBLES: [u32; 4] = [0, 0x4444_4444, 0x8888_8888, 0xCCCC_CCCC];
        const PLANES: [u32; 4] = [0, 0x00FF_0000, 0xFF00_0000, 0xFFFF_0000];
        let Some(view) = self.chr_view else {
            unreachable!("pixel_span tested it");
        };
        let mut shown = [0u16; 16];
        for (out, &value) in shown.iter_mut().zip(table) {
            *out = (value as u16 & grey) | emphasis;
        }
        let background = self.mux & 0x08 != 0;
        let sprites = self.mux & 0x10 != 0;
        let ciram_page =
            |v: u16| (view.ciram_a10(0x2000 | (v & 0x0FFF)).unwrap_or(0) as usize) << 10;
        let mut v = self.v;
        let mut page = ciram_page(v);
        let patterns = (((self.ctrl & 0x10) as u16) << 8) | (v >> 12);
        // The tile before (`middle`) and one pixel of the one before that (`oldest`).
        let s = [self.bg_lo, self.bg_hi, self.at_lo, self.at_hi];
        let (mut oldest, mut middle, mut bytes) = (0u32, 0u32, 0u32);
        for (plane, &s) in s.iter().enumerate() {
            let byte = (s >> 7) & 0xFF;
            oldest |= ((s >> 15) as u32) << (28 + plane);
            middle |= SPREAD[byte as usize] << plane;
            bytes |= (byte as u32) << (8 * plane);
        }
        let mut bytes_before = bytes;
        let (mut nt, mut at_byte) = (self.nt_latch, self.at_byte);
        let (mut lo, mut hi, mut at) = (self.lo_latch, self.hi_latch, self.at_latch & 3);
        let fine = self.x as u32;
        let mut dot = dot;
        let mut ends = (0u8, 0u8);
        while dot + 7 <= last {
            let newest = SPREAD[lo as usize] | (SPREAD[hi as usize] << 1) | NIBBLES[at as usize];
            let n = if !background {
                0
            } else if fine == 0 {
                (oldest >> 28) | (middle << 4)
            } else {
                let from = 4 * (fine - 1);
                (middle >> from) | ((newest << 4) << (28 - from))
            };
            let x0 = (dot - 2) as usize;
            let line: [u8; 8] = self.sprite_line[x0..x0 + 8].try_into().unwrap();
            let row: &mut [u16; 8] = (&mut self.picture[base + x0..base + x0 + 8])
                .try_into()
                .unwrap();
            if u64::from_ne_bytes(line) == 0 {
                for (p, out) in row.iter_mut().enumerate() {
                    *out = shown[((n >> (4 * p)) & 15) as usize];
                }
                ends = (table[((n >> 24) & 15) as usize], table[(n >> 28) as usize]);
            } else {
                // `sprite_mix`, right of the left column and left of pixel 255.
                let mut values = [0u8; 8];
                for (p, out) in values.iter_mut().enumerate() {
                    let mut bg = ((n >> (4 * p)) & 15) as u8;
                    if bg & 3 == 0 {
                        bg = 0;
                    }
                    let sprite = line[p];
                    let index = if sprite != 0 && sprites {
                        if bg != 0 && sprite & IS_SPRITE0 != 0 {
                            self.status |= SPRITE0;
                        }
                        if bg != 0 && sprite & BEHIND != 0 {
                            bg
                        } else {
                            sprite & 0x1F
                        }
                    } else {
                        bg
                    };
                    *out = self.palette[index as usize];
                }
                for (out, &value) in row.iter_mut().zip(values.iter()) {
                    *out = (value as u16 & grey) | emphasis;
                }
                ends = (values[6], values[7]);
            }
            oldest = middle;
            middle = newest;
            bytes_before = bytes;
            bytes = lo as u32 | ((hi as u32) << 8) | PLANES[at as usize];
            // The next tile's four fetches.
            if PLAIN {
                nt = self.ciram[(page | (v as usize & 0x3FF)) & 0x7FF];
                at_byte = self.ciram
                    [(page | 0x3C0 | ((v as usize >> 4) & 0x38) | ((v as usize >> 2) & 7)) & 0x7FF];
                (lo, hi) = view.pattern_pair(patterns | ((nt as u16) << 4));
            } else {
                (nt, at_byte, lo, hi) = view.tile::<false>(&self.ciram, page, v, patterns);
            }
            at = (at_byte >> (((v >> 4) & 4) | (v & 2))) & 3;
            if v & 0x1F == 31 {
                v = (v & !0x1F) ^ 0x0400;
                page = ciram_page(v);
            } else {
                v += 1;
            }
            dot += 8;
            if self.latching && (nt == 0xFD || nt == 0xFE) {
                break;
            }
        }
        self.v = v;
        (self.nt_latch, self.at_byte) = (nt, at_byte);
        (self.lo_latch, self.hi_latch, self.at_latch) = (lo, hi, at);
        self.bus_data = hi;
        // S after the last tile, R << 7: R the two tiles' bytes.
        let shifter = |plane: u32, low: u32| {
            let r = (((bytes_before >> (8 * plane)) & 0xFF) << 8) | ((bytes >> (8 * plane)) & 0xFF);
            ((r << 7) | low) as u16
        };
        self.bg_lo = shifter(0, 0);
        self.bg_hi = shifter(1, 0x7F);
        // (The attribute's bytes are all 0s or all 1s: what its bits shift in.)
        self.at_lo = shifter(2, (bytes >> 16) & 0x7F);
        self.at_hi = shifter(3, (bytes >> 24) & 0x7F);
        (dot, ends)
    }

    /// Turbo (step 4): a whole tile's 8 pixels in `pixel_span` (pixels `x0..x0 + 8`,
    /// dots `x0 + 2..` with the first a reload), as `pixel_value` then `shift`, and
    /// after the first `reload`, would give them, sprite 0's hit noted; the
    /// shifters left as those 8 dots leave them.
    ///
    /// Each shifter S: the first dot shifts it once, and the reload replaces the low
    /// byte with the latch L, so R = ((S << 1) & 0xFF00) | L, and the next 7 dots
    /// shift R. Pixel p reads bit 15 - x of the shifter after p shifts: for p = 0
    /// that is S's bit 15 - x; for p >= 1, R's bit 16 - x - p (the bits shifted in
    /// at the bottom never reach bit 15 - x within 7 shifts). In
    /// W = ((S << 1) & 0x1FF00) | L, both are bit 16 - x - p: the 8 pixels are W's
    /// bits 16 - x down to 9 - x.
    #[inline(always)]
    fn tile_pixels(&mut self, x0: usize) -> [u8; 8] {
        let (lo, hi, alo, ahi) = self.tile_shift();
        let mux = self.mux;
        let mut values = [0u8; 8];
        let no_sprites = self.sprite_line[x0..x0 + 8].iter().all(|&s| s == 0);
        for (p, out) in values.iter_mut().enumerate() {
            let x = x0 + p;
            let bit = 7 - p as u32;
            let mut bg: u8 = 0;
            if mux & 0x08 != 0 && (x >= 8 || mux & 0x02 != 0) {
                bg = ((((hi >> bit) & 1) << 1) | ((lo >> bit) & 1)) as u8;
                if bg != 0 {
                    bg |= ((((ahi >> bit) & 1) << 3) | (((alo >> bit) & 1) << 2)) as u8;
                }
            }
            let index = if no_sprites {
                bg
            } else {
                self.sprite_mix(x, bg, self.sprite_line[x])
            };
            *out = self.palette[index as usize];
        }
        values
    }

    /// Turbo (step 4): a tile's four planes as bytes, pixel p in bit 7 - p (see
    /// `tile_pixels`), and the shifters left as the tile's 8 dots leave them.
    #[inline(always)]
    fn tile_shift(&mut self) -> (u32, u32, u32, u32) {
        let at = self.at_latch;
        let fill = |set: bool| if set { 0xFFu32 } else { 0 };
        let w = |s: u16, low: u32| (((s as u32) << 1) & 0x1FF00) | low;
        let shift = 9 - self.x as u32;
        let lo = (w(self.bg_lo, self.lo_latch as u32) >> shift) & 0xFF;
        let hi = (w(self.bg_hi, self.hi_latch as u32) >> shift) & 0xFF;
        let alo = (w(self.at_lo, fill(at & 1 != 0)) >> shift) & 0xFF;
        let ahi = (w(self.at_hi, fill(at & 2 != 0)) >> shift) & 0xFF;
        // The shifters after the 8 dots: R shifted 7 more times, 1s shifted into
        // bg_hi, the attribute's bits into at_lo and at_hi.
        let r = |s: u16, low: u32| (((s as u32) << 1) & 0xFF00) | low;
        self.bg_lo = (r(self.bg_lo, self.lo_latch as u32) << 7) as u16;
        self.bg_hi = ((r(self.bg_hi, self.hi_latch as u32) << 7) | 0x7F) as u16;
        self.at_lo = ((r(self.at_lo, fill(at & 1 != 0)) << 7) | (fill(at & 1 != 0) & 0x7F)) as u16;
        self.at_hi = ((r(self.at_hi, fill(at & 2 != 0)) << 7) | (fill(at & 2 != 0) & 0x7F)) as u16;
        (lo, hi, alo, ahi)
    }

    /// Turbo (step 4): `tile_pixels` for a tile with no sprite pixel, right of the
    /// left column (no clipping): each pixel's background index is its four plane
    /// bits (`SPREAD`: a byte's bit 7 - p to nibble p), 0 when its two pattern bits
    /// are (the attribute then does not count, as in `pixel_value`). `table` maps
    /// an index to its palette value (`pixel_span` builds it: the palette, entry 0
    /// for the indices with no pattern bit). Returns the 8 palette values.
    #[inline(always)]
    fn tile_plain(&mut self, table: &[u8; 16]) -> [u8; 8] {
        let (lo, hi, alo, ahi) = self.tile_shift();
        let mut values = [table[0]; 8];
        if self.mux & 0x08 != 0 {
            let n = SPREAD[lo as usize]
                | (SPREAD[hi as usize] << 1)
                | (SPREAD[alo as usize] << 2)
                | (SPREAD[ahi as usize] << 3);
            for (p, out) in values.iter_mut().enumerate() {
                *out = table[((n >> (4 * p)) & 15) as usize];
            }
        }
        values
    }

    /// Turbo (step 4): sprite evaluation's part of dots `first..=last` of a pixel
    /// span (see `pixel_span`), with the `oam2_frozen` clears at dots 63 and 255
    /// in its order. Dots up to 64 only clear secondary OAM (`evaluate`'s first
    /// arm), done at once. No delayed effect is due inside the span when it starts
    /// (`run_to`), so the only ones applied here are the overflows evaluation
    /// schedules itself, on their dots, as `step` does. Leaves `time` at `start`.
    fn evaluate_span(&mut self, line: i32, first: i32, last: i32, start: i64) {
        let ticks = self.dot_ticks;
        let clear_end = last.min(64);
        if first <= clear_end {
            self.oam_bus = 0xFF;
            // Even dots 2k clear secondary OAM byte k - 1.
            let from = ((first + 1) >> 1) - 1;
            let to = (clear_end >> 1) - 1;
            if from <= to {
                self.oam2[from as usize..=to as usize].fill(0xFF);
            }
            if (first..=clear_end).contains(&63) {
                self.oam2_frozen = false;
            }
        }
        #[cfg(feature = "ppu-ticks")]
        let t0 = crate::ticks::now();
        #[cfg(feature = "ppu-ticks")]
        let _timer = Timer(t0, (last - first.max(65) + 1).max(0) as u64);
        let mut dot = first.max(65);
        while dot <= last {
            self.time = start + (dot - first + 1) as i64 * ticks;
            while let Some(&(due, event)) = self.events.first() {
                if due > self.time {
                    break;
                }
                self.events.remove(0);
                self.apply(event);
            }
            if self.eval_done && self.eval_hold < 0 && self.events.is_empty() && dot > 65 {
                self.evaluation_done_to(dot, last);
                if (dot..=last).contains(&255) {
                    self.oam2_frozen = false;
                }
                break;
            }
            if dot & 1 != 0
                && dot != 65
                && dot < last
                && self.eval_hold < 0
                && !self.eval_done
                && self.copying == 0
                && self.events.is_empty()
            {
                // Turbo (step 14): the scan past sprites not on the line, a dot
                // pair at a time (see `evaluate_skip`); it stops before a sprite
                // in range, which the dots below then take.
                let to = self.evaluate_skip(line, dot, last);
                if to > dot {
                    if (dot..to).contains(&255) {
                        self.oam2_frozen = false;
                    }
                    dot = to;
                    continue;
                }
            }
            if dot & 1 != 0 && dot != 65 && self.eval_hold < 0 {
                // evaluate's odd arm.
                self.oam_bus = self.oam[self.oam_addr as usize];
            } else {
                self.evaluate(line, dot);
            }
            if dot == 255 {
                self.oam2_frozen = false;
            }
            dot += 1;
        }
        self.time = start;
    }

    /// Turbo (step 14): `evaluate` on the dot pairs (odd `dot`, `dot + 1`), from
    /// `dot` while the pair is inside `..=last`, whose sprite is not on the line,
    /// with no hold, no copy, no event pending and evaluation not done (the caller
    /// checked these for the first; a pair here changes none of them but
    /// `eval_done`, tested each time). The odd dot reads OAM at the address to the
    /// bus; the even dot finds it out of range: below 32 bytes of secondary OAM it
    /// writes the byte there and steps to the next sprite, past them (the overflow
    /// search) it puts secondary OAM's first byte on the bus and steps diagonally;
    /// either way it notes the address it stepped from. A pair schedules nothing,
    /// so nothing is due between. Returns the odd dot after the last pair taken
    /// (`dot` when none).
    fn evaluate_skip(&mut self, line: i32, dot: i32, last: i32) -> i32 {
        let height = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        let index = self.oam2_index;
        let mut address = self.oam_addr;
        let mut dot = dot;
        while dot < last && !self.eval_done {
            let value = self.oam[address as usize];
            if Self::in_range(line, value, height) {
                break;
            }
            self.step_from = address;
            if index < 32 {
                self.oam_bus = value;
                self.oam2[index] = value;
                address = address.wrapping_add(4) & 0xFC;
                if address < 4 {
                    self.eval_done = true;
                }
            } else {
                self.oam_bus = self.oam2[0];
                let n = ((address >> 2) + 1) & 0x3F;
                address = (n << 2) | (address.wrapping_add(1) & 3);
                if n == 0 {
                    self.eval_done = true;
                }
            }
            self.oam_addr = address;
            dot += 2;
        }
        dot
    }

    /// Turbo (step 4): `evaluate` on dots `first..=last` (65 < first, 256 >= last)
    /// once evaluation is done, no hold and no event pending: every even dot sets the
    /// bus from secondary OAM (its index no longer moves), notes the address and
    /// steps it to the next sprite (`(a + 4) & 0xFC`); every odd dot reads OAM there.
    fn evaluation_done_to(&mut self, first: i32, last: i32) {
        let evens = (last >> 1) - ((first - 1) >> 1);
        if evens > 0 {
            let a = (self.oam_addr.wrapping_add(4) & 0xFC) as u32;
            let before_last = if evens == 1 {
                self.oam_addr
            } else {
                ((a + 4 * (evens as u32 - 2)) & 0xFF) as u8
            };
            self.step_from = before_last;
            self.oam_addr = ((a + 4 * (evens as u32 - 1)) & 0xFF) as u8;
        }
        if last & 1 == 0 {
            self.oam_bus = self.oam2[self.oam2_index & 31];
        } else if first <= last {
            self.oam_bus = self.oam[self.oam_addr as usize];
        }
    }

    /// The rest of `_step` once the dot and line are known.
    fn dot_work(&mut self, line: i32, dot: i32, rendering: bool) {
        if dot == DOTS - 3 {
            self.skip_sample = self.mask & 0x18;
        }
        if let Some(refresh) = self.timing.oam_refresh {
            if dot & 1 == 0 && dot != 0 && refresh.0 <= line && line <= refresh.1 {
                self.oam_addr = self.oam_addr.wrapping_add(1);
            }
        }
        if dot == 1 {
            if line == self.timing.vblank_line {
                if !self.vbl_suppress {
                    self.status |= VBL;
                    self.nmi = self.ctrl & 0x80 != 0;
                }
                self.vbl_suppress = false;
            } else if line == self.prerender_line {
                self.status &= !(VBL | SPRITE0 | OVERFLOW);
                self.nmi = false;
                self.resetting = false;
            }
        }
        let visible = (line as usize) < HEIGHT;
        if visible || line == self.prerender_line {
            if visible && (1..=WIDTH as i32).contains(&dot) && self.mask & 0x18 != 0 {
                self.evaluate(line, dot);
            }
            if self.waking {
                self.waking = false;
                self.wake(line, dot);
            } else if self.fading != 0 {
                self.fading -= 1;
                if self.fading != 0 {
                    self.fade(line, dot);
                } else {
                    self.after_fade(line, dot);
                }
            } else if rendering {
                if self.oam_corrupt.is_some() && self.mask & 0x18 != 0 {
                    self.corrupt_oam();
                }
                self.render(line, dot);
                if self.dark {
                    self.dark = false;
                }
            } else if visible && (2..=WIDTH as i32 + 1).contains(&dot) {
                self.fill_backdrop(line, dot, dot);
            }
        } else {
            self.waking = false;
            self.fading = 0;
        }
    }

    fn next_line(&mut self, line: i32) -> i32 {
        if (line as usize) < HEIGHT && self.timing.border {
            self.blank_border(line);
        }
        let mut line = line + 1;
        if line == self.timing.lines {
            line = 0;
            self.frame += 1;
        }
        self.line = line;
        line
    }

    fn blank_border(&mut self, line: i32) {
        let base = line as usize * WIDTH;
        let picture = &mut self.picture;
        if line == 0 {
            picture[base..base + WIDTH].fill(BORDER);
        } else {
            picture[base] = BORDER;
            picture[base + 1] = BORDER;
            picture[base + WIDTH - 2] = BORDER;
            picture[base + WIDTH - 1] = BORDER;
        }
    }

    fn line_start(&mut self, line: i32, skipped: bool) {
        self.leaking = 0;
        if self.zh {
            self.zh = false;
            let now = self.time;
            let ticks = self.dot_ticks;
            for n in 0..8 {
                let lane = &mut self.lanes[n];
                if lane.zero <= now && lane.x != 0 {
                    lane.zero = now + lane.x as i64 * ticks;
                    lane.x = 0;
                    if skipped {
                        self.leaking |= 1 << n;
                    }
                }
            }
        }
        if (line as usize) < HEIGHT && self.on {
            self.plan_sprites(0);
        }
    }

    // -- rendering ---------------------------------------------------------

    fn render(&mut self, line: i32, dot: i32) {
        let visible = (line as usize) < HEIGHT;
        if dot <= WIDTH as i32 + 1 {
            if dot == 0 {
                if self.watch && self.time - self.nt_340_time == self.dot_ticks {
                    let address = self.bg_pattern(self.v);
                    self.ale(address);
                }
                return;
            }
            if dot >= 2 {
                if visible {
                    if self.dark {
                        self.fill_backdrop(line, dot, dot);
                    } else {
                        self.pixel(line, (dot - 2) as usize);
                    }
                }
                if !self.dark {
                    self.shift();
                } else if self.reload_pending {
                    self.reload_pending = false;
                    self.reload();
                }
            }
            if dot == 63 || dot == 255 {
                self.oam2_frozen = false;
            }
            if dot <= WIDTH as i32 {
                self.background_fetch(dot);
                if dot == WIDTH as i32 {
                    self.increment_y();
                }
            } else {
                if !self.dark {
                    self.reload();
                }
                self.oam_addr = 0;
                if visible {
                    self.lanes_shifted(WIDTH);
                }
                self.sprite0_line = self.sprite0_next;
                self.sprite_fetch(line, dot, visible);
                self.v = (self.v & !0x041F) | (self.t & 0x041F);
            }
        } else if dot <= 320 {
            self.oam_addr = 0;
            if line == self.prerender_line && (280..=304).contains(&dot) {
                self.v = (self.v & !0x7BE0) | (self.t & 0x7BE0);
            }
            self.sprite_fetch(line, dot, visible);
        } else if dot <= 336 {
            if dot >= 322 {
                if !self.dark {
                    self.shift();
                } else if self.reload_pending {
                    self.reload_pending = false;
                    self.reload();
                }
            }
            self.background_fetch(dot);
            if dot == 321 && !self.oam2_frozen {
                self.oam2_fetch += 1;
                if self.oam2_fetch >= 32 {
                    self.oam2_fetch = 0;
                    self.oam2_frozen = true;
                }
            }
            self.oam_bus = self.oam2[self.oam2_fetch & 31];
        } else {
            if dot == 337 && !self.dark {
                self.shift();
                self.reload();
            } else if dot == 339 {
                self.zh = true;
                self.oam2_frozen = false;
            }
            let address = 0x2000 | (self.v & 0x0FFF);
            if dot & 1 == 0 {
                self.nt_latch = self.fetch(address);
                if dot == 340 {
                    self.nt_340_time = self.time;
                }
            } else if self.watch {
                self.ale(address);
            }
        }
    }

    fn shift(&mut self) {
        self.bg_lo <<= 1;
        self.bg_hi = (self.bg_hi << 1) | 1;
        let at = self.at_latch as u16;
        self.at_lo = (self.at_lo << 1) | (at & 1);
        self.at_hi = (self.at_hi << 1) | (at >> 1);
    }

    fn reload(&mut self) {
        self.bg_lo = (self.bg_lo & 0xFF00) | self.lo_latch as u16;
        self.bg_hi = (self.bg_hi & 0xFF00) | self.hi_latch as u16;
        let at = self.at_latch;
        self.at_lo = (self.at_lo & 0xFF00) | if at & 1 != 0 { 0xFF } else { 0 };
        self.at_hi = (self.at_hi & 0xFF00) | if at & 2 != 0 { 0xFF } else { 0 };
    }

    fn attribute_address(v: u16) -> u16 {
        0x23C0 | (v & 0x0C00) | ((v >> 4) & 0x38) | ((v >> 2) & 0x07)
    }

    fn background_fetch(&mut self, dot: i32) {
        let phase = (dot - 1) & 7;
        let v = self.v;
        match phase {
            0 => {
                if dot >= 9 && !self.dark {
                    self.reload();
                }
                if self.watch {
                    self.ale(0x2000 | (v & 0x0FFF));
                }
            }
            1 => self.nt_latch = self.fetch(0x2000 | (v & 0x0FFF)),
            2 => {
                if self.watch {
                    self.ale(Self::attribute_address(v));
                }
            }
            3 => self.at_byte = self.fetch(Self::attribute_address(v)),
            4 => {
                if self.watch {
                    let address = self.bg_pattern(v);
                    self.ale(address);
                }
            }
            5 => {
                let address = self.bg_pattern(v);
                self.lo_latch = self.fetch(address);
            }
            6 => {
                if self.watch {
                    let address = self.bg_pattern(v) | 8;
                    self.ale(address);
                }
            }
            _ => {
                let address = self.bg_pattern(v) | 8;
                self.hi_latch = self.fetch(address);
                self.at_latch = (self.at_byte >> (((v >> 4) & 4) | (v & 2))) & 3;
                if v & 0x1F == 31 {
                    self.v = (v & !0x1F) ^ 0x0400;
                } else {
                    self.v = v + 1;
                }
            }
        }
    }

    fn bg_pattern(&self, v: u16) -> u16 {
        (((self.ctrl & 0x10) as u16) << 8) | ((self.nt_latch as u16) << 4) | (v >> 12)
    }

    fn increment_y(&mut self) {
        let mut v = self.v;
        if v & 0x7000 != 0x7000 {
            self.v = v + 0x1000;
            return;
        }
        v &= !0x7000;
        let mut y = (v >> 5) & 31;
        if y == 29 {
            y = 0;
            v ^= 0x0800;
        } else if y == 31 {
            y = 0;
        } else {
            y += 1;
        }
        self.v = (v & !0x03E0) | (y << 5);
    }

    fn pixel(&mut self, line: i32, x: usize) {
        let value = self.pixel_value(x);
        self.set_pixel(line, x, value);
    }

    /// Pixel `x`'s palette value (sprite 0's hit noted), not yet drawn.
    #[inline(always)]
    fn pixel_value(&mut self, x: usize) -> u8 {
        let mux = self.mux;
        let mut bg: u8 = 0;
        if mux & 0x08 != 0 && (x >= 8 || mux & 0x02 != 0) {
            let shift = 15 - self.x as u16;
            bg = ((((self.bg_hi >> shift) & 1) << 1) | ((self.bg_lo >> shift) & 1)) as u8;
            if bg != 0 {
                bg |=
                    ((((self.at_hi >> shift) & 1) << 3) | (((self.at_lo >> shift) & 1) << 2)) as u8;
            }
        }
        let sprite = self.sprite_line[x];
        let index = self.sprite_mix(x, bg, sprite);
        self.palette[index as usize]
    }

    /// Pixel `x`'s palette index from its background index and its sprite line
    /// entry (sprite 0's hit noted).
    #[inline(always)]
    fn sprite_mix(&mut self, x: usize, bg: u8, sprite: u8) -> u8 {
        let mux = self.mux;
        if sprite != 0 && mux & 0x10 != 0 && (x >= 8 || mux & 0x04 != 0) {
            if bg != 0 && sprite & IS_SPRITE0 != 0 && x != 255 {
                self.status |= SPRITE0;
            }
            if bg != 0 && sprite & BEHIND != 0 {
                bg
            } else {
                sprite & 0x1F
            }
        } else {
            bg
        }
    }

    /// Record pixel `x` of `line` as computed now, and draw it.
    fn set_pixel(&mut self, line: i32, x: usize, value: u8) {
        self.prev_pixel = self.last_pixel;
        self.prev_value = self.last_value;
        self.prev_pixel_time = self.last_pixel_time;
        let index = line as usize * WIDTH + x;
        self.last_pixel = index as i64;
        self.last_value = value;
        self.last_pixel_time = self.time;
        let mask = self.mask;
        let mut value = value as u16;
        if mask & 0x01 != 0 {
            value &= 0x30;
        }
        self.picture[index] = value | (((mask & 0xE0) as u16) << 1);
    }

    // -- sprites -----------------------------------------------------------

    fn in_range(line: i32, value: u8, height: i32) -> bool {
        let d = line - value as i32;
        0 <= d && d < height
    }

    fn evaluate(&mut self, line: i32, dot: i32) {
        if dot <= 64 {
            self.oam_bus = 0xFF;
            if dot & 1 == 0 {
                self.oam2[((dot >> 1) - 1) as usize] = 0xFF;
            }
            return;
        }
        if dot & 1 != 0 {
            if dot == 65 {
                self.oam2_index = 0;
                self.copying = 0;
                self.eval_done = false;
                self.sprite0_next = false;
                self.eval_hold = -1;
            }
            if self.eval_hold >= 0 {
                self.oam_addr = self.eval_hold as u8;
                self.eval_hold = -1;
            }
            self.oam_bus = self.oam[self.oam_addr as usize];
            return;
        }
        let value = self.oam_bus;
        let mut address = self.oam_addr;
        self.step_from = address;
        let index = self.oam2_index;
        let height = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        if self.eval_done {
            self.oam_bus = self.oam2[index & 31];
            self.oam_addr = address.wrapping_add(4) & 0xFC;
            return;
        }
        if index < 32 {
            self.oam2[index] = value;
            if self.copying != 0 {
                self.copying -= 1;
                self.oam2_index = index + 1;
                if index == 31 {
                    self.oam2_frozen = true;
                }
                if address == 0xFF {
                    self.copying |= COPY_WRAPPED;
                }
                address = address.wrapping_add(1);
                if self.copying & 3 == 0 {
                    if !Self::in_range(line, value, height) {
                        address &= 0xFC;
                    }
                    if self.copying & COPY_WRAPPED != 0 {
                        self.eval_done = true;
                    }
                    self.copying = 0;
                }
            } else if Self::in_range(line, value, height) {
                if dot == 66 {
                    self.sprite0_next = true;
                }
                self.copying = 3;
                self.oam2_index = index + 1;
                address = address.wrapping_add(1);
            } else {
                address = address.wrapping_add(4) & 0xFC;
                if address < 4 {
                    self.eval_done = true;
                }
            }
            self.oam_addr = address;
            return;
        }
        self.oam_bus = self.oam2[0];
        if self.copying != 0 {
            self.copying -= 1;
            address = address.wrapping_add(1);
            if self.copying == 0 {
                if !Self::in_range(line, value, height) {
                    address &= 0xFC;
                }
                self.eval_done = true;
            }
        } else if Self::in_range(line, value, height) {
            self.schedule(0, Event::SetOverflow);
            self.copying = 3;
            address = address.wrapping_add(1);
        } else {
            let n = ((address >> 2) + 1) & 0x3F;
            address = (n << 2) | (address.wrapping_add(1) & 3);
            if n == 0 {
                self.eval_done = true;
            }
        }
        self.oam_addr = address;
    }

    fn last_eval_step(&mut self) {
        if self.dot & 1 == 0 {
            self.oam_addr = self.step_from.wrapping_add(1);
        }
        self.oam2_index = (self.oam2_index + (self.copying & 3) as usize).min(32);
        self.copying = 0;
    }

    fn sprite_fetch(&mut self, line: i32, dot: i32, visible: bool) {
        let line = if visible { line } else { line & 0xFF };
        let slot = ((dot - 257) >> 3) as usize;
        let phase = (dot - 257) & 7;
        if dot == 257 {
            self.oam2_fetch = 0;
        } else if phase <= 3 && !self.oam2_frozen {
            self.oam2_fetch += 1;
        }
        let address = self.oam2_fetch & 31;
        match phase {
            0 => {
                if slot == 0 {
                    self.sprite_count = if visible {
                        self.oam2_index.min(32) >> 2
                    } else {
                        8
                    };
                }
                self.fetch_y = self.oam2[address];
                self.oam_bus = self.fetch_y;
                self.garbage = 0x2000 | (self.v & 0x0FFF);
                if self.watch {
                    let g = self.garbage;
                    self.ale(g);
                }
            }
            1 => {
                self.fetch_tile = self.oam2[address];
                self.oam_bus = self.fetch_tile;
                let a = (0x2000 | (self.v & 0x0F00)) | (self.garbage & 0xFF);
                self.nt_latch = self.fetch(a);
            }
            2 => {
                let attr = self.oam2[address];
                self.fetch_attr = attr;
                self.oam_bus = attr;
                self.lanes[slot].attr = attr;
                if self.watch {
                    self.ale(0x2000 | (self.v & 0x0FFF));
                }
            }
            3 => {
                let x = self.oam2[address];
                self.oam_bus = x;
                self.fetch(0x2000 | (self.v & 0x0FFF));
                let now = self.time;
                let ticks = self.dot_ticks;
                let lane = &mut self.lanes[slot];
                lane.x = x;
                if lane.zero > now {
                    lane.zero = now + x as i64 * ticks;
                }
            }
            4 => {
                if self.watch {
                    let a = self.sprite_pattern(line, self.fetch_y);
                    self.ale(a);
                }
            }
            5 => {
                let a = self.sprite_pattern(line, self.fetch_y);
                let lo = self.fetch(a);
                self.lanes[slot].lo = self.lane_bits(slot, visible, line, self.fetch_y, lo);
            }
            6 => {
                if self.watch {
                    let a = self.sprite_pattern(line, self.fetch_y) | 8;
                    self.ale(a);
                }
            }
            _ => {
                let a = self.sprite_pattern(line, self.fetch_y) | 8;
                let hi = self.fetch(a);
                self.lanes[slot].hi = self.lane_bits(slot, visible, line, self.fetch_y, hi);
            }
        }
        if phase >= 3 {
            self.oam_bus = self.oam2[address];
        }
    }

    fn lane_bits(&self, slot: usize, visible: bool, line: i32, y: u8, bits: u8) -> u8 {
        let height = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        if slot >= self.sprite_count || !(visible || Self::in_range(line, y, height)) {
            return 0;
        }
        if self.fetch_attr & 0x40 != 0 {
            REVERSE[bits as usize]
        } else {
            bits
        }
    }

    fn sprite_pattern(&self, line: i32, y: u8) -> u16 {
        let tile = self.fetch_tile as u16;
        let mut row = ((line - y as i32) & 0xFF) as u16;
        if self.ctrl & 0x20 != 0 {
            if self.fetch_attr & 0x80 != 0 {
                row = 15 - (row & 15);
            }
            return ((tile & 1) << 12) | ((tile & 0xFE) << 4) | ((row & 8) << 1) | (row & 7);
        }
        if self.fetch_attr & 0x80 != 0 {
            row = 7 - (row & 7);
        }
        (((self.ctrl & 0x08) as u16) << 9) | (tile << 4) | (row & 7)
    }

    #[allow(clippy::needless_range_loop)] // n indexes the lanes, the plan and the leak mask
    fn plan_sprites(&mut self, x1: usize) {
        self.sprite_line = [0; WIDTH];
        let now = self.time;
        let ticks = self.dot_ticks;
        let sprite0 = self.sprite0_line;
        let mut plan = [0usize; 8];
        for n in 0..8 {
            let Lane {
                lo, hi, attr, zero, ..
            } = self.lanes[n];
            let start = if zero <= now {
                x1
            } else {
                x1 + whole_dots(zero - now, ticks) as usize
            };
            plan[n] = start;
            if start >= WIDTH || (lo | hi) == 0 {
                continue;
            }
            let mut flags = 0x10 | ((attr & 3) << 2) | if attr & 0x20 != 0 { BEHIND } else { 0 };
            if n == 0 && sprite0 {
                flags |= IS_SPRITE0;
            }
            for (x, bit) in (start..).zip((0..8).rev()) {
                if x >= WIDTH {
                    break;
                }
                let pixel = (((hi >> bit) & 1) << 1) | ((lo >> bit) & 1);
                let at = if bit == 7 && self.leaking & (1 << n) != 0 {
                    x1
                } else {
                    x
                };
                if pixel != 0 && self.sprite_line[at] == 0 {
                    self.sprite_line[at] = flags | pixel;
                }
            }
        }
        self.plan = plan;
    }

    fn lanes_shifted(&mut self, x0: usize) {
        for (lane, &start) in self.lanes.iter_mut().zip(self.plan.iter()) {
            if start < x0 {
                let n = (x0 - start).min(8) as u32;
                lane.lo = ((lane.lo as u16) << n) as u8;
                lane.hi = ((lane.hi as u16) << n) as u8;
            }
        }
        self.plan = [WIDTH; 8];
    }

    // -- the PPU bus -------------------------------------------------------

    fn ale(&mut self, address: u16) {
        if let Some(level) = self.a12_level {
            let a12 = ((address >> 12) & 1) as u8;
            if a12 == level {
                return;
            }
            self.a12_level = Some(a12);
        }
        let time = self.time;
        self.cart.ppu_address(address, time);
    }

    /// A rendering fetch (/RD), at this dot's time.
    fn fetch(&mut self, address: u16) -> u8 {
        let mut address = address;
        if let Some(octal) = self.octal.take() {
            address = (address & 0x3F00) | octal;
        }
        // Turbo: the same two lookups through the view (docs/multicore-design.md).
        if let Some(view) = &self.chr_view {
            let value = match address >= 0x2000 {
                true => match view.ciram_a10(address) {
                    Some(a10) => {
                        view.nametable(&self.ciram, (a10 as usize) << 10, address as usize & 0x3FF)
                    }
                    None => view.ppu_read(address).unwrap_or((address & 0xFF) as u8),
                },
                false => view.ppu_read(address).unwrap_or((address & 0xFF) as u8),
            };
            self.bus_data = value;
            if self.refill_from_fetch {
                self.refill_from_fetch = false;
                self.buffer = value;
            }
            return value;
        }
        if self.tell_time {
            self.cart.ppu_time(self.time - self.dot_ticks + 1);
        }
        if address >= 0x2000 {
            if let Some(a10) = self.cart.ciram_a10(address) {
                let value = self.ciram[((a10 as usize) << 10) | (address as usize & 0x3FF)];
                self.bus_data = value;
                if self.refill_from_fetch {
                    self.refill_from_fetch = false;
                    self.buffer = value;
                }
                return value;
            }
        }
        let time = self.time;
        let value = self
            .cart
            .ppu_read(address, time)
            .unwrap_or((address & 0xFF) as u8);
        self.bus_data = value;
        if self.refill_from_fetch {
            self.refill_from_fetch = false;
            self.buffer = value;
        }
        value
    }

    fn fetch_address(&self, dot: i32) -> u16 {
        let v = self.v;
        if dot <= WIDTH as i32 || (321..=336).contains(&dot) {
            let phase = (dot - 1) & 7;
            if phase == 1 {
                return 0x2000 | (v & 0x0FFF);
            }
            if phase == 3 {
                return Self::attribute_address(v);
            }
            return self.bg_pattern(v) | if phase == 7 { 8 } else { 0 };
        }
        if dot <= 320 {
            let phase = (dot - 257) & 7;
            if phase == 1 {
                return self.garbage;
            }
            if phase == 3 {
                return 0x2000 | (v & 0x0FFF);
            }
            let line = if (self.line as usize) < HEIGHT {
                self.line
            } else {
                self.line & 0xFF
            };
            return self.sprite_pattern(line, self.fetch_y) | if phase == 7 { 8 } else { 0 };
        }
        0x2000 | (v & 0x0FFF)
    }

    fn ale_address(&self, dot: i32) -> u16 {
        if dot > 340 {
            return self.bg_pattern(self.v);
        }
        if (257..=320).contains(&dot) && matches!((dot - 257) & 7, 0 | 2) {
            return 0x2000 | (self.v & 0x0FFF);
        }
        self.fetch_address(dot + 1)
    }

    fn settle(&mut self, high: u16, low: u16, steps: u32) -> u16 {
        let mut low = low;
        for _ in 0..steps {
            low = self.bus_read(high | low) as u16;
        }
        low
    }

    pub fn bus_read(&mut self, address: u16) -> u8 {
        let address = address & 0x3FFF;
        if self.tell_time {
            self.cart.ppu_time(self.time - self.dot_ticks + 1);
        }
        if address >= 0x2000 {
            if let Some(a10) = self.cart.ciram_a10(address) {
                return self.ciram[((a10 as usize) << 10) | (address as usize & 0x3FF)];
            }
        }
        let time = self.time;
        self.cart
            .ppu_read(address, time)
            .unwrap_or((address & 0xFF) as u8)
    }

    pub fn bus_write(&mut self, address: u16, value: u8) {
        let address = address & 0x3FFF;
        if self.tell_time {
            // (A nametable's address is looked up with `ciram_a10`, as a read's is.)
            let t = self.time - self.dot_ticks + 1;
            if address >= 0x2000 {
                self.cart.ppu_time(t);
            } else {
                self.cart.ppu_time_of_write(t);
            }
        }
        if address >= 0x2000 {
            if let Some(a10) = self.cart.ciram_a10(address) {
                self.ciram[((a10 as usize) << 10) | (address as usize & 0x3FF)] = value;
                return;
            }
        }
        let time = self.time;
        self.cart.ppu_write(address, value, time);
    }

    fn oam2_row(&self) -> usize {
        let dot = self.dot;
        if (1..=64).contains(&dot) {
            return ((dot - 1) >> 1) as usize;
        }
        if (65..=256).contains(&dot) {
            let index = self.oam2_index;
            return if index >= 32 {
                0
            } else {
                ((index + 3) & !3) & 31
            };
        }
        self.oam2_fetch & 31
    }

    /// Master ticks before the access point at which a write to `register`
    /// takes effect: $2003's load, on NTSC.
    pub fn write_lead(&self, register: u16) -> i64 {
        if register == 3 && !self.timing.delayed_oamaddr {
            OAMADDR_LEAD_TICKS
        } else {
            0
        }
    }

    fn write_oam_addr(&mut self, value: u8) {
        self.oam_addr = value;
        let dot = self.dot;
        if dot & 1 != 0
            && (65..WIDTH as i32).contains(&dot)
            && (self.line as usize) < HEIGHT
            && self.mask & 0x18 != 0
        {
            self.eval_hold = value as i32;
        }
    }

    fn write_oam_refreshing(&mut self, value: u8) {
        let address = self.oam_addr;
        self.write_oam(value);
        if (self.dot + 1) & 1 == 0 {
            self.oam_addr = address;
        }
    }

    fn write_oam(&mut self, value: u8) {
        let address = self.oam_addr;
        self.oam[address as usize] = if address & 3 == 2 {
            value & 0xE3
        } else {
            value
        };
        self.oam_addr = address.wrapping_add(1);
    }

    fn corrupt_oam(&mut self) {
        let row = self.oam_corrupt.take().expect("a row to corrupt");
        let source = (self.oam_addr & 0xF8) as usize;
        let copy: [u8; 8] = self.oam[source..source + 8].try_into().unwrap();
        self.oam[row * 8..row * 8 + 8].copy_from_slice(&copy);
        self.oam2[row] = self.oam2[0];
    }

    fn wake(&mut self, line: i32, dot: i32) {
        let visible = (line as usize) < HEIGHT;
        if visible && (2..=WIDTH as i32 + 1).contains(&dot) {
            self.fill_backdrop(line, dot, dot);
        }
        if dot & 1 != 0 && dot <= 339 {
            let address;
            if dot <= WIDTH as i32 || dot >= 321 {
                let phase = (dot - 1) & 7;
                if phase <= 2 || dot >= 337 {
                    address = 0x2000 | (self.v & 0x0FFF);
                } else {
                    address = self.fetch_address(dot + 1);
                }
                if phase == 2 {
                    self.octal = Some(address & 0xFF);
                }
            } else {
                address = self.fetch_address(dot + 1);
            }
            if self.watch {
                self.ale(address);
            }
        }
        if visible && dot < WIDTH as i32 {
            self.plan_sprites(dot as usize);
        }
        self.dark = true;
    }

    fn latch_mux(&mut self, bits: u8, value: u8) {
        self.mux = (self.mux & !bits) | (value & bits);
    }

    /// PPUMASK as if written long ago: rendering state follows at once.
    pub fn set_mask(&mut self, value: u8) {
        self.mask = value;
        self.mux = value;
        self.on = value & 0x18 != 0;
        self.target = self.on;
        self.waking = false;
        self.dark = false;
        self.fading = 0;
    }

    fn wake_up(&mut self) {
        self.on = true;
        self.waking = true;
        self.fading = 0;
    }

    fn fade(&mut self, line: i32, dot: i32) {
        if (line as usize) < HEIGHT && (2..=WIDTH as i32 + 1).contains(&dot) {
            let x = (dot - 2) as usize;
            let sprite = self.sprite_line[x];
            let mux = self.mux;
            if sprite != 0 && mux & 0x10 != 0 && (x >= 8 || mux & 0x04 != 0) {
                let value = self.palette[(sprite & 0x1F) as usize];
                self.set_pixel(line, x, value);
            } else {
                self.fill_backdrop(line, dot, dot);
            }
        }
        if (2..=WIDTH as i32 + 1).contains(&dot) || (322..=337).contains(&dot) {
            self.shift();
        }
        if (1..=WIDTH as i32).contains(&dot) || (321..=336).contains(&dot) {
            let phase = (dot - 1) & 7;
            let v = self.v;
            match phase {
                0 => {
                    if dot >= 9 {
                        self.reload();
                    }
                }
                1 => self.nt_latch = (v & 0xFF) as u8,
                3 => self.at_byte = (0xC0 | ((v >> 4) & 0x38) | ((v >> 2) & 0x07)) as u8,
                5 => self.lo_latch = (v & 0xFF) as u8,
                7 => {
                    self.hi_latch = (v & 0xFF) as u8;
                    self.at_latch = (self.at_byte >> (((v >> 4) & 4) | (v & 2))) & 3;
                    self.v = if v & 0x1F == 31 {
                        (v & !0x1F) ^ 0x0400
                    } else {
                        v + 1
                    };
                    self.reload_pending = true;
                }
                _ => {}
            }
            if dot == WIDTH as i32 {
                self.increment_y();
            }
        } else if dot == WIDTH as i32 + 1 {
            self.reload();
            self.v = (self.v & !0x041F) | (self.t & 0x041F);
        } else if WIDTH as i32 + 1 < dot && dot <= 320 {
            self.sprite_fade(line, dot);
        } else if dot == 337 {
            self.reload();
        }
    }

    fn after_fade(&mut self, line: i32, dot: i32) {
        if (line as usize) < HEIGHT && (2..=WIDTH as i32 + 1).contains(&dot) {
            self.fill_backdrop(line, dot, dot);
        }
        if (2..=WIDTH as i32 + 1).contains(&dot) || (322..=337).contains(&dot) {
            self.shift();
            if self.reload_pending {
                self.reload_pending = false;
                self.reload();
            }
        }
    }

    fn sprite_fade(&mut self, line: i32, dot: i32) {
        let visible = (line as usize) < HEIGHT;
        let line = if visible { line } else { line & 0xFF };
        let slot = ((dot - 257) >> 3) as usize;
        let phase = (dot - 257) & 7;
        if dot == 257 {
            self.oam2_fetch = 0;
        } else if phase <= 3 && !self.oam2_frozen {
            self.oam2_fetch += 1;
        }
        let address = self.oam2_fetch & 31;
        match phase {
            0 => self.fetch_y = self.oam2[address],
            1 => self.fetch_tile = self.oam2[address],
            2 => {
                self.fetch_attr = self.oam2[address];
                self.lanes[slot].attr = self.fetch_attr;
            }
            3 => {
                let x = self.oam2[address];
                let now = self.time;
                let ticks = self.dot_ticks;
                let lane = &mut self.lanes[slot];
                lane.x = x;
                if lane.zero > now {
                    lane.zero = now + x as i64 * ticks;
                }
            }
            5 => {
                let bits = (self.v & 0xFF) as u8;
                self.lanes[slot].lo = self.lane_bits(slot, visible, line, self.fetch_y, bits);
            }
            7 => {
                let bits = (self.v & 0xFF) as u8;
                self.lanes[slot].hi = self.lane_bits(slot, visible, line, self.fetch_y, bits);
            }
            _ => {}
        }
    }

    fn turn_off(&mut self) {
        self.on = false;
        self.waking = false;
        self.fading = 2;
        if (self.line as usize) < HEIGHT && self.dot <= WIDTH as i32 {
            self.lanes_shifted(((self.dot + 1) as usize).min(WIDTH));
        }
    }

    /// Rendering is on and this is a line on which the PPU fetches.
    pub fn rendering_now(&self) -> bool {
        self.on && ((self.line as usize) < HEIGHT || self.line == self.prerender_line)
    }

    // -- the CPU's registers -----------------------------------------------

    /// The OAM row a rendering start will overwrite, if a mid-line turn-off
    /// armed one (the reference's `_oam_corrupt`, read by its tests).
    pub fn oam_corrupt(&self) -> Option<usize> {
        self.oam_corrupt
    }

    pub fn read_register(&mut self, register: u16) -> u8 {
        if register == 2 {
            let mut value = (self.status & 0xE0) | (self.decayed_latch() & 0x1F);
            let mask = self.timing.identifier_mask;
            if mask != 0 {
                // an RC2C05's identifier in place of the latch (machine::Timing)
                value = (value & !mask) | self.timing.identifier;
            }
            if self.line == self.timing.vblank_line && self.dot == 0 {
                self.vbl_suppress = true;
            }
            self.status &= !VBL;
            self.nmi = false;
            self.w = 0;
            self.drive(value, 0xE0);
            return value;
        }
        if register == 4 {
            let value = if !self.rendering_now() {
                self.oam[self.oam_addr as usize]
            } else if self.line == self.prerender_line && (1..=64).contains(&self.dot) {
                0xFF
            } else {
                self.oam_bus
            };
            self.drive(value, 0xFF);
            return value;
        }
        if register == 7 {
            let v = self.v & 0x3FFF;
            let value;
            if v >= 0x3F00 {
                let mut p = self.palette[palette_index(v)];
                if self.mask & 0x01 != 0 {
                    p &= 0x30;
                }
                value = p | (self.decayed_latch() & 0xC0);
                self.drive(value, 0x3F);
            } else {
                value = self.buffer;
                self.drive(value, 0xFF);
            }
            if self.time >= self.read_in_flight_until {
                let dots = DELAY_2007_INCREMENT;
                self.read_in_flight_until = self.time + (dots + 1) * self.dot_ticks;
                if self.rendering_now() {
                    self.schedule(DELAY_2007_READ_ALE, Event::Read2007Ale);
                }
                self.schedule(dots, Event::Complete2007Read);
            }
            return value;
        }
        self.decayed_latch()
    }

    // -- the I/O latch -----------------------------------------------------

    fn drive(&mut self, value: u8, bits: u8) {
        self.latch = (self.latch & !bits) | (value & bits);
        let now = self.time;
        for (bit, time) in self.latch_times.iter_mut().enumerate() {
            if (bits >> bit) & 1 != 0 {
                *time = now;
            }
        }
    }

    fn decayed_latch(&mut self) -> u8 {
        let mut latch = self.latch;
        if latch != 0 {
            let limit = self.time - self.latch_decay_ticks;
            for (bit, &time) in self.latch_times.iter().enumerate() {
                if (latch >> bit) & 1 != 0 && time < limit {
                    latch &= !(1 << bit);
                }
            }
            self.latch = latch;
        }
        latch
    }

    /// A register read's value as M2 falls, the cycle's end.
    pub fn end_read(&self, register: u16, value: u8) -> u8 {
        if register == 2 {
            let mut value = (value & 0x9F) | (self.status & 0x60);
            let mask = self.timing.identifier_mask & 0x60;
            if mask != 0 {
                // the RC2C05-02's identifier covers the overflow bit
                value = (value & !mask) | (self.timing.identifier & mask);
            }
            return value;
        }
        value
    }

    fn read_2007_ale(&mut self) {
        let dot = self.dot + 1;
        if self.rendering_now() && dot & 1 == 0 && (2..=340).contains(&dot) {
            let address = self.fetch_address(dot);
            let low = self.octal.unwrap_or(address & 0xFF);
            self.octal = Some(self.settle(address & 0x3F00, low, 7));
        }
    }

    fn complete_2007_read(&mut self) {
        if self.rendering_now() {
            let dot = self.dot + 1;
            if dot & 1 == 0 && (2..=340).contains(&dot) {
                if self.octal.is_none() {
                    self.octal = Some(self.fetch_address(dot) & 0xFF);
                }
                self.refill_from_fetch = true;
            } else if dot & 1 != 0 {
                let high = self.fetch_address(dot + 1) & 0x3F00;
                let low = self.settle(high, self.bus_data as u16, 3);
                self.buffer = self.bus_read(high | low);
                self.octal = Some(low);
            } else {
                self.refill_from_fetch = true;
            }
        } else {
            let v = self.v & 0x3FFF;
            let value = self.bus_read(if v >= 0x3F00 { v - 0x1000 } else { v });
            if !self.resetting {
                self.buffer = value;
            }
        }
        self.increment_after_2007();
    }

    fn increment_after_2007(&mut self) {
        if self.rendering_now() {
            let v = self.v;
            self.v = if v & 0x1F == 31 {
                (v & !0x1F) ^ 0x0400
            } else {
                v + 1
            };
            self.increment_y();
        } else {
            self.v = (self.v + if self.ctrl & 0x04 != 0 { 32 } else { 1 }) & 0x7FFF;
            if self.watch {
                let a = self.v & 0x3FFF;
                self.ale(a);
            }
        }
    }

    /// A CPU write; `early` is the open-bus value the data bus holds at the
    /// start of the write cycle (None: valid for the whole cycle); `phase`:
    /// master ticks from the access to the start of the dot the PPU is in.
    pub fn write_register(&mut self, register: u16, value: u8, early: Option<u8>, phase: i64) {
        self.drive(value, 0xFF);
        let mut register = register;
        if register < 2 && self.timing.swapped_control {
            register ^= 1; // the RC2C05: $2000 is PPUMASK, $2001 PPUCTRL
        }
        match register {
            0 => {
                if self.resetting {
                    return;
                }
                self.ctrl = value;
                self.t = (self.t & !0x0C00) | (((value & 0x03) as u16) << 10);
                self.nmi = value & 0x80 != 0 && self.status & VBL != 0;
            }
            1 => {
                if self.resetting {
                    return;
                }
                if self.rendering_now() && value & 0x18 == 0 {
                    if (self.line as usize) < HEIGHT
                        && (65..WIDTH as i32).contains(&self.dot)
                        && self.mask & 0x18 != 0
                    {
                        self.last_eval_step();
                    }
                    if self.timing.oam_corruption {
                        self.oam_corrupt = Some(self.oam2_row());
                    }
                } else if value & 0x18 != 0 && (self.line as usize) < HEIGHT {
                    self.oam_corrupt = None;
                }
                self.mask = value;
                let target = value & 0x18 != 0;
                if target != self.target {
                    self.target = target;
                    self.schedule(
                        1,
                        if target {
                            Event::WakeUp
                        } else {
                            Event::TurnOff
                        },
                    );
                }
                self.schedule(1, Event::LatchMux(0x0A, value));
                self.schedule(2, Event::LatchMux(0x14, value));
                let grey: u8 = if value & 0x01 != 0 { 0x30 } else { 0x3F };
                let first: u8 = if early.unwrap_or(value) & 0x01 != 0 {
                    0x30
                } else {
                    0x3F
                };
                let ticks = self.dot_ticks;
                if self.prev_pixel_time == self.time - ticks {
                    let index = self.prev_pixel as usize;
                    self.picture[index] =
                        (self.prev_value & first) as u16 | (self.picture[index] & 0x1C0);
                }
                if self.last_pixel_time == self.time {
                    let colour = (self.last_value & grey) as u16;
                    self.picture[self.last_pixel as usize] =
                        colour | (((value & 0xE0) as u16) << 1);
                } else if self.last_pixel_time == self.time - ticks {
                    let index = self.last_pixel as usize;
                    self.picture[index] =
                        (self.last_value & first) as u16 | (self.picture[index] & 0x1C0);
                }
            }
            3 => {
                if !self.timing.delayed_oamaddr {
                    self.write_oam_addr(value);
                } else {
                    let lost = match self.timing.oam_refresh {
                        Some(refresh) => {
                            refresh.0 <= self.line && self.line <= refresh.1 && phase == 1
                        }
                        None => false,
                    };
                    if !lost {
                        self.schedule(DELAY_2003_DELAYED, Event::SetOamAddr(value));
                    }
                }
            }
            4 => {
                if self.rendering_now() {
                    self.oam_addr = self.oam_addr.wrapping_add(4) & 0xFC;
                } else if self
                    .timing
                    .oam_refresh
                    .is_some_and(|r| r.0 <= self.line && self.line <= r.1)
                {
                    self.schedule(DELAY_2004_REFRESH, Event::WriteOamRefreshing(value));
                } else {
                    self.write_oam(value);
                }
            }
            5 => {
                if self.resetting {
                    return;
                }
                if self.w == 0 {
                    self.t = (self.t & !0x001F) | (value >> 3) as u16;
                    self.x = value & 0x07;
                } else {
                    self.t = (self.t & !0x73E0)
                        | (((value & 0x07) as u16) << 12)
                        | (((value & 0xF8) as u16) << 2);
                }
                self.w ^= 1;
            }
            6 => {
                if self.resetting {
                    return;
                }
                if self.w == 0 {
                    self.t = (self.t & 0x00FF) | (((value & 0x3F) as u16) << 8);
                } else {
                    self.t = (self.t & 0x7F00) | value as u16;
                    self.schedule(DELAY_2006_COPY, Event::CopyT);
                }
                self.w ^= 1;
            }
            7 => {
                self.schedule(DELAY_2007_WRITE, Event::Write2007(value));
                self.schedule(DELAY_2007_INCREMENT, Event::Increment2007);
            }
            _ => {}
        }
    }

    fn copy_t(&mut self) {
        if self.rendering_now() {
            let dot = self.dot + 1;
            if dot & 1 == 0 && (2..=340).contains(&dot) && self.octal.is_none() {
                self.octal = Some(self.fetch_address(dot) & 0xFF);
            }
        }
        self.v = self.t;
        if self.watch && !self.rendering_now() {
            let a = self.v & 0x3FFF;
            self.ale(a);
        }
    }

    /// (Turbo, step 25.) A write to $2007 with nothing drawn, its two delayed effects (the
    /// byte written 3 dots on, `v` stepped 4 dots on) made now; false, and nothing done,
    /// unless nobody can tell. Nothing reaches the PPU in those dots but the second write
    /// of an INC or the like, which finds what it would have found: a STA is followed by
    /// two reads for the next instruction, and a DMA reads no register. So it needs that
    /// nothing else is pending, that rendering is settled and does not start (`until`: the
    /// next event or the run's end), that neither address is the palette's (the backdrop
    /// shows it), and for a board that watches A12 that its level stays.
    pub fn write_2007_settled(&mut self, value: u8, until: i64) -> bool {
        let v = self.v & 0x3FFF;
        let next = (self.v + if self.ctrl & 0x04 != 0 { 32 } else { 1 }) & 0x7FFF;
        if !self.events.is_empty()
            || self.time + (DELAY_2007_INCREMENT + 2) * self.dot_ticks >= until
            || self.rendering_now()
            || self.waking
            || self.fading != 0
            || self.dark
            || self.on != self.target
            || v >= 0x3F00
            || next & 0x3FFF >= 0x3F00
            || (self.watch && self.a12_level != Some(((next >> 12) & 1) as u8))
        {
            return false;
        }
        self.drive(value, 0xFF);
        // (A late board is told the dot the write would have come at.)
        let now = self.time;
        self.time = now + (DELAY_2007_WRITE + 1) * self.dot_ticks;
        self.bus_write(v, value);
        self.time = now;
        self.v = next;
        true
    }

    fn write_2007(&mut self, v: u16, value: u8) {
        let mut v = v;
        let mut value = value;
        if self.rendering_now() {
            let dot = self.dot + 1;
            if dot & 1 != 0 {
                v = self.ale_address(dot);
                value = (v & 0xFF) as u8;
            } else {
                v = (self.ale_address(dot + 1) & 0x3F00) | value as u16;
            }
        }
        if v >= 0x3F00 {
            self.palette[palette_index(v)] = value & 0x3F;
        } else {
            self.bus_write(v, value);
        }
    }

    /// A DMA write to $2004.
    pub fn oam_dma_write(&mut self, value: u8) {
        self.write_register(4, value, None, 0);
    }
}

/// $3F10/$14/$18/$1C are the cells of $3F00/$04/$08/$0C.
pub fn palette_index(address: u16) -> usize {
    let index = (address & 0x1F) as usize;
    if index & 0x13 == 0x10 {
        index & 0x0F
    } else {
        index
    }
}

/// (Feature `ppu-ticks`.) Adds the time since its start to evaluate_span's
/// region when dropped (the function has more than one way out).
#[cfg(feature = "ppu-ticks")]
struct Timer(u64, u64);

#[cfg(feature = "ppu-ticks")]
impl Drop for Timer {
    fn drop(&mut self) {
        crate::ticks::add(crate::ticks::EVALUATE, crate::ticks::now() - self.0, self.1);
    }
}
