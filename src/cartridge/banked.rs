// SPDX-License-Identifier: MIT
//! What most mappers share: PRG and CHR in windows, PRG-RAM, the CIRAM wiring
//! (`banked.py`).
//!
//! The reference's mappers subclass `Banked`; here a mapper holds a
//! [`Banked`] and the connector's defaults forward to it (see the notes in
//! `connector.rs`).

use super::connector::Cartridge;
use super::ines::RomImage;

/// CIRAM A10 per nametable arrangement: horizontal mirroring takes PPU A11,
/// vertical takes A10, single-screen a constant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mirroring {
    Horizontal,
    Vertical,
    ScreenA,
    ScreenB,
}
pub use Mirroring::{
    Horizontal as HORIZONTAL, ScreenA as SCREEN_A, ScreenB as SCREEN_B, Vertical as VERTICAL,
};

/// (Turbo.) A passive board's PPU side as a value the PPU reads without the
/// cartridge object: `base_ciram_a10` and `base_ppu_read`, line for line, over a
/// copy of the CHR offsets and the mirroring and pointers to the CHR and
/// four-screen VRAM bytes (docs/multicore-design.md). Taken at sync points (bank and
/// mirroring changes are CPU writes, which are); the bytes behind the pointers are
/// written only through $2007, a register access, also a sync point. The pointers
/// stay valid while the cartridge does: a board retakes the view whenever a run
/// begins (a state load, which replaces the vectors, happens between runs).
#[derive(Clone, Copy)]
pub struct ChrView {
    chr: *const u8,
    chr_len: usize,
    chr_offsets: [usize; 8],
    mirroring: Mirroring,
    four_screen: bool,
    vram: *const u8,
    vram_len: usize,
    /// (Step 36.) The two nametables that CIRAM's halves would be, in CHR instead (Sunsoft-4):
    /// where each begins.
    pages: Option<[usize; 2]>,
    /// (Step 37.) The MMC5's extended attributes, for background tiles: its RAM (1 KiB), whose
    /// byte at a tile's place has the tile's colours and 4 KiB bank, and the banks' upper bits.
    extended: Option<(*const u8, usize)>,
}

// SAFETY: the bytes are read through the view only while no other thread writes
// them (the sync-point protocol above); the view itself is plain data.
unsafe impl Send for ChrView {}

impl ChrView {
    /// The same bytes through other CHR offsets and another mirroring (the MMC5's).
    pub fn with(self, chr_offsets: [usize; 8], mirroring: Mirroring) -> ChrView {
        ChrView {
            chr_offsets,
            mirroring,
            four_screen: false,
            ..self
        }
    }

    /// The same with the nametables in CHR, 1 KiB each from these offsets.
    pub fn with_pages(self, pages: [usize; 2]) -> ChrView {
        ChrView {
            pages: Some(pages),
            ..self
        }
    }

    /// The same for background tiles with the MMC5's extended attributes; None if CHR is not of
    /// a size that wraps by a mask.
    pub fn with_extended(self, ram: &[u8; 0x400], high: u16) -> Option<ChrView> {
        (self.chr_len.is_power_of_two() && self.chr_len >= 0x1000).then_some(ChrView {
            extended: Some((ram.as_ptr(), (high as usize) << 6)),
            ..self
        })
    }

    /// Nothing but CIRAM and the eight windows: `tile::<true>` may be asked.
    #[inline(always)]
    pub fn plain(&self) -> bool {
        self.pages.is_none() && self.extended.is_none()
    }

    /// The four fetches of the background tile at `v`: the nametable's and the attributes'
    /// byte and the pattern's two. `page` as for `nametable`; `patterns` the pattern table
    /// and the row in the tile.
    #[inline(always)]
    pub fn tile<const PLAIN: bool>(
        &self,
        ciram: &[u8; 0x800],
        page: usize,
        v: u16,
        patterns: u16,
    ) -> (u8, u8, u8, u8) {
        let place = v as usize & 0x3FF;
        let attribute = 0x3C0 | ((v as usize >> 4) & 0x38) | ((v as usize >> 2) & 7);
        if PLAIN {
            debug_assert!(self.plain());
            let nt = ciram[(page | place) & 0x7FF];
            let (lo, hi) = self.pattern_pair(patterns | ((nt as u16) << 4));
            return (nt, ciram[(page | attribute) & 0x7FF], lo, hi);
        }
        let nt = self.nametable(ciram, page, place);
        let pattern = patterns | ((nt as u16) << 4);
        let Some((ram, high)) = self.extended else {
            let (lo, hi) = self.pattern_pair(pattern);
            return (nt, self.nametable(ciram, page, attribute), lo, hi);
        };
        // SAFETY: `place` is under $400, the RAM's length; see the type's note.
        let byte = unsafe { *ram.add(place) };
        let bank = high | (byte as usize & 0x3F);
        let i = ((bank << 12) | (pattern as usize & 0xFFF)) & (self.chr_len - 1);
        assert!(i + 8 < self.chr_len);
        // SAFETY: in bounds (just checked); see the type's note.
        let (lo, hi) = unsafe { (*self.chr.add(i), *self.chr.add(i + 8)) };
        (nt, (byte >> 6) * 0x55, lo, hi)
    }

    /// `tile::<false>`, out of the way of the others' code.
    #[cold]
    #[inline(never)]
    pub fn tile_of_any_view(
        &self,
        ciram: &[u8; 0x800],
        page: usize,
        v: u16,
        patterns: u16,
    ) -> (u8, u8, u8, u8) {
        self.tile::<false>(ciram, page, v, patterns)
    }

    /// A nametable's or attribute's byte: `page` 0 or $400 (A10 as the mirroring makes it),
    /// `offset` under $400; in CIRAM or in CHR. Not for a four-screen board.
    #[inline(always)]
    pub fn nametable(&self, ciram: &[u8; 0x800], page: usize, offset: usize) -> u8 {
        debug_assert!(!self.four_screen && offset < 0x400);
        match self.pages {
            None => ciram[(page | offset) & 0x7FF],
            Some(pages) => {
                let i = pages[(page >> 10) & 1] + offset;
                assert!(i < self.chr_len);
                // SAFETY: in bounds (just checked); see the type's note.
                unsafe { *self.chr.add(i) }
            }
        }
    }

    /// `base_ciram_a10`.
    #[inline(always)]
    pub fn ciram_a10(&self, address: u16) -> Option<u8> {
        if self.four_screen {
            return None;
        }
        Some(match self.mirroring {
            VERTICAL => ((address >> 10) & 1) as u8,
            HORIZONTAL => ((address >> 11) & 1) as u8,
            SCREEN_A => 0,
            SCREEN_B => 1,
        })
    }

    /// Whether the nametables are two pages by A10 (`ciram_a10` is Some for every address, and
    /// `nametable` has the bytes).
    #[inline(always)]
    pub fn two_nametables(&self) -> bool {
        !self.four_screen
    }

    /// A background tile's two pattern bytes, at `address` (bit 3 clear) and
    /// `address | 8`, as two `ppu_read`s give them: the same 1 KiB window.
    #[inline(always)]
    pub fn pattern_pair(&self, address: u16) -> (u8, u8) {
        let a = address as usize;
        debug_assert!(a < 0x2000 && a & 8 == 0);
        let i = self.chr_offsets[a >> 10] + (a & 0x3FF);
        assert!(i + 8 < self.chr_len);
        // SAFETY: in bounds (just checked); see the type's note.
        unsafe { (*self.chr.add(i), *self.chr.add(i + 8)) }
    }

    /// `base_ppu_read` (bounds-checked, so a wrong offset can only panic).
    #[inline(always)]
    pub fn ppu_read(&self, address: u16) -> Option<u8> {
        let a = address as usize;
        if address < 0x2000 {
            let i = self.chr_offsets[a >> 10] + (a & 0x3FF);
            assert!(i < self.chr_len);
            // SAFETY: in bounds (just checked); see the type's note.
            return Some(unsafe { *self.chr.add(i) });
        }
        if self.four_screen {
            let i = a & 0x0FFF;
            assert!(i < self.vram_len);
            // SAFETY: in bounds (just checked); see the type's note.
            return Some(unsafe { *self.vram.add(i) });
        }
        None
    }
}

/// PRG in four 8 KiB windows at $8000, CHR in eight 1 KiB windows, PRG-RAM at $6000.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Banked {
    #[serde(skip, default = "crate::state::live_image")]
    pub image: RomImage,
    pub cpu_cycle_ticks: i64,
    #[serde(with = "crate::state::rom_bytes::prg")]
    pub prg: Vec<u8>,
    pub chr_writable: bool,
    #[serde(with = "crate::state::rom_bytes::chr")]
    pub chr: Vec<u8>,
    pub prg_ram: Vec<u8>,
    pub prg_ram_enabled: bool,
    pub prg_ram_writable: bool,
    pub prg_ram_offset: usize,
    pub prg_ram_mask: usize,
    pub battery: bool,
    /// (Turbo, step 31.) While a clocked board runs late: the end of the last cycle its `m2`
    /// was called for (`late_clock!`). Not state.
    #[serde(skip)]
    pub clocked: i64,
    pub prg_offsets: [usize; 4],
    pub chr_offsets: [usize; 8],
    pub four_screen: bool,
    pub vram: Vec<u8>,
    pub mirroring: Mirroring,
}

impl Banked {
    pub fn new(image: RomImage, cpu_cycle_ticks: i64) -> Banked {
        let board = image.board.clone();
        let mut prg = image.prg.clone();
        if !prg.is_empty() && prg.len() < 0x2000 {
            prg = prg.repeat(0x2000 / prg.len());
        }
        let chr_ram = board.chr_ram + board.chr_nvram;
        let chr_writable = image.chr.is_empty();
        let chr = if image.chr.is_empty() {
            vec![0; if chr_ram != 0 { chr_ram } else { 0x2000 }]
        } else {
            image.chr.clone()
        };
        let ram_size = board.prg_ram + board.prg_nvram;
        let four_screen = board.mirroring == '4';
        let mut banked = Banked {
            image,
            cpu_cycle_ticks,
            prg,
            chr_writable,
            chr,
            prg_ram: vec![0; ram_size],
            prg_ram_enabled: ram_size > 0,
            prg_ram_writable: true,
            prg_ram_offset: 0,
            prg_ram_mask: ram_size.min(0x2000).wrapping_sub(1),
            battery: board.battery || board.prg_nvram > 0,
            clocked: 0,
            prg_offsets: [0; 4],
            chr_offsets: [0; 8],
            four_screen,
            vram: vec![0; if four_screen { 0x1000 } else { 0 }],
            mirroring: HORIZONTAL,
        };
        banked.set_mirroring(if board.mirroring == 'V' {
            VERTICAL
        } else {
            HORIZONTAL
        });
        banked
    }

    // -- banking helpers ---------------------------------------------------

    /// Point `size_kib` KiB of CPU space from 8 KiB window `window` at `bank`.
    ///
    /// `bank` may be negative, as Python's arithmetic makes it (a last bank of
    /// an image too small to have one): the offset is Python's modulo.
    pub fn map_prg(&mut self, window: usize, size_kib: usize, bank: i64) {
        let base = bank * size_kib as i64 * 1024;
        let len = self.prg.len().max(1) as i64;
        for i in 0..size_kib / 8 {
            self.prg_offsets[window + i] = (base + i as i64 * 0x2000).rem_euclid(len) as usize;
        }
    }

    /// Point `size_kib` KiB of PPU space from 1 KiB window `window` at `bank`.
    pub fn map_chr(&mut self, window: usize, size_kib: usize, bank: i64) {
        let base = bank * size_kib as i64 * 1024;
        let len = self.chr.len().max(1) as i64;
        for i in 0..size_kib {
            self.chr_offsets[window + i] = (base + i as i64 * 0x400).rem_euclid(len) as usize;
        }
    }

    pub fn set_mirroring(&mut self, mode: Mirroring) {
        self.mirroring = mode;
    }

    /// An AND-type bus conflict: the ROM drives the byte at `address` as the CPU writes.
    pub fn bus_conflict(&self, address: u16, value: u8) -> u8 {
        value
            & self.prg[self.prg_offsets[(address as usize >> 13) & 3] + (address as usize & 0x1FFF)]
    }

    // -- the connector, as Banked does it (the trait's defaults call these) --

    pub fn base_cpu_read(&self, address: u16, _t: i64) -> Option<u16> {
        let a = address as usize;
        if address >= 0x8000 {
            return Some(self.prg[self.prg_offsets[(a >> 13) & 3] + (a & 0x1FFF)] as u16);
        }
        if address >= 0x6000 && self.prg_ram_enabled {
            return Some(self.prg_ram[self.prg_ram_offset + (a & self.prg_ram_mask)] as u16);
        }
        None
    }

    pub fn base_cpu_write(&mut self, address: u16, value: u8, _t: i64) {
        if (0x6000..0x8000).contains(&address) && self.prg_ram_enabled && self.prg_ram_writable {
            let a = address as usize;
            self.prg_ram[self.prg_ram_offset + (a & self.prg_ram_mask)] = value;
        }
    }

    /// (Turbo.) This board's PPU side as a [`ChrView`].
    pub fn chr_view(&self) -> ChrView {
        ChrView {
            chr: self.chr.as_ptr(),
            chr_len: self.chr.len(),
            chr_offsets: self.chr_offsets,
            mirroring: self.mirroring,
            four_screen: self.four_screen,
            vram: self.vram.as_ptr(),
            vram_len: self.vram.len(),
            pages: None,
            extended: None,
        }
    }

    pub fn base_ciram_a10(&self, address: u16) -> Option<u8> {
        if self.four_screen {
            return None;
        }
        Some(match self.mirroring {
            VERTICAL => ((address >> 10) & 1) as u8,
            HORIZONTAL => ((address >> 11) & 1) as u8,
            SCREEN_A => 0,
            SCREEN_B => 1,
        })
    }

    pub fn base_ppu_read(&self, address: u16, _t: i64) -> Option<u8> {
        let a = address as usize;
        if address < 0x2000 {
            return Some(self.chr[self.chr_offsets[a >> 10] + (a & 0x3FF)]);
        }
        if self.four_screen {
            return Some(self.vram[a & 0x0FFF]);
        }
        None
    }

    pub fn base_ppu_write(&mut self, address: u16, value: u8, _t: i64) {
        let a = address as usize;
        if address < 0x2000 {
            if self.chr_writable {
                self.chr[self.chr_offsets[a >> 10] + (a & 0x3FF)] = value;
            }
        } else if self.four_screen {
            self.vram[a & 0x0FFF] = value;
        }
    }

    pub fn base_battery_ram(&self) -> Option<Vec<u8>> {
        if self.battery {
            Some(self.prg_ram.clone())
        } else {
            None
        }
    }
}

/// `Banked` itself is a cartridge: NROM is no more than its windows.
impl Cartridge for Banked {
    fn banked(&self) -> Option<&Banked> {
        Some(self)
    }
    fn ram_writes_pass(&self) -> bool {
        true
    }
    // Turbo: base_ppu_read and base_ciram_a10 are lookups (`&self`, the time unused).
    fn ppu_passive(&self) -> bool {
        true
    }
    // Turbo: no IRQ source (irq() is the trait's false).
    fn irq_never(&self) -> bool {
        true
    }
    // Turbo: base_cpu_read's $8000-$FFFF arm.
    fn prg_rom_pages(&self) -> Option<(&[u8], [usize; 4])> {
        Some((&self.prg, self.prg_offsets))
    }
    // Turbo: base_ciram_a10 and base_ppu_read as a view.
    fn chr_view(&self) -> Option<ChrView> {
        Some(Banked::chr_view(self))
    }
    fn banked_mut(&mut self) -> Option<&mut Banked> {
        Some(self)
    }
}
