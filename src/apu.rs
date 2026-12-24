// SPDX-License-Identifier: MIT
//! The 2A03's sound unit: five channels, the frame counter, $4015, the DMC's
//! DMA request (`apu.py`; its module notes give the sources and the clocks).
//!
//! The board calls [`Apu::clock`] once per CPU cycle, before the cycle's
//! access; [`Apu::put`] says whether the current cycle is an APU put. The
//! floating-point mixer and filters do the reference's operations in its
//! order, so the samples are the same doubles.

use crate::machine::ApuTables;
use std::f64::consts::PI;

/// The box filter's rate, in host samples.
pub const OVERSAMPLE: usize = 4;
/// The decimating low-pass's length, at the box filter's rate.
pub const TAPS: usize = 96;

/// A Blackman-windowed sinc low-pass at `cutoff` Hz for samples at `rate`,
/// unity gain at DC.
pub fn lowpass_taps(cutoff: f64, rate: f64, count: usize) -> Vec<f64> {
    let middle = (count - 1) as f64 / 2.0;
    let fc = cutoff / rate;
    let mut taps = Vec::with_capacity(count);
    for i in 0..count {
        let x = i as f64 - middle;
        let sinc = if x == 0.0 {
            2.0 * fc
        } else {
            (2.0 * PI * fc * x).sin() / (PI * x)
        };
        let phase = 2.0 * PI * i as f64 / (count - 1) as f64;
        taps.push(sinc * (0.42 - 0.5 * phase.cos() + 0.08 * (2.0 * phase).cos()));
    }
    // Python's sum() on PyPy 3.11: plain left-to-right addition from 0.
    let mut total = 0.0;
    for &t in &taps {
        total += t;
    }
    taps.iter().map(|t| t / total).collect()
}

/// The 44,100 Hz rate's taps, `lowpass_taps(19_845.0, 176_400.0, TAPS)`, as
/// bits: the reference's own (famicom-python's `lowpass_taps` on PyPy 3.11,
/// glibc 2.39), which this board's formula gives to the bit on Linux and
/// Windows. A table because the taps come from `sin` and `cos`, and libms
/// differ in the last bit: devkitARM's newlib (the Nintendo 3DS) changed four
/// of these, and so every audio sample, while the pictures and the cycles
/// stayed exact. In the reference's order; `set_sample_rate` reverses them.
pub const TAPS_44100: [u64; TAPS] = [
    0xBBF6D2A29F5C508F,
    0x3EC67C6A4C665EF0,
    0x3EDF904EFD3229BD,
    0x3EB0EDF6BC26F023,
    0xBEFEAB1C1D45608F,
    0xBF13AF735F303D7B,
    0xBF1A3BFFA62F44DA,
    0xBF0D8DEC9F0F4FAD,
    0x3F142F40B076F3F1,
    0x3F30DF9552D0A0B9,
    0x3F3896F44427D22E,
    0x3F33C0FD29E45884,
    0xBEF91F544DAFE33B,
    0xBF40CBFBD3DA3B5C,
    0xBF4E133870059BED,
    0xBF4E8672039A81D2,
    0xBF37F505FA3A8139,
    0x3F460AA767D9E64D,
    0x3F5C54183A5E5AE3,
    0x3F61AE10B1449260,
    0x3F57E80ED3911713,
    0xBF379343E4A83461,
    0xBF655B00E5A2574F,
    0xBF70C84B4DDDDF06,
    0xBF6E5A28CCE7A391,
    0xBF514A8C74E04834,
    0x3F68C03C32BBCECE,
    0x3F7B15F78AEA36A5,
    0x3F7ECD167E511380,
    0x3F7234A23F40B0AE,
    0xBF6079106BC006C8,
    0xBF82C35A2C06B0FC,
    0xBF8B014A9A5B8A80,
    0xBF8672AAA1BE9F3F,
    0xBF604476EB9D0F08,
    0x3F85CA2EA0B2BC1E,
    0x3F95725A8629FF26,
    0x3F97146851562D62,
    0x3F8865CFAB1014E8,
    0xBF82450D9EFB4CF6,
    0xBFA053086F167909,
    0xBFA7131E96A07EBC,
    0xBFA30C809689C645,
    0xBF65EFD8CF95121A,
    0x3FAC3364949BA8DD,
    0x3FBF9CCBED824FB8,
    0x3FC79A9EB127C63C,
    0x3FCC31204697AB1D,
    0x3FCC31204697AB1D,
    0x3FC79A9EB127C63C,
    0x3FBF9CCBED824FB8,
    0x3FAC3364949BA8DD,
    0xBF65EFD8CF95121A,
    0xBFA30C809689C645,
    0xBFA7131E96A07EBE,
    0xBFA053086F16790B,
    0xBF82450D9EFB4CF8,
    0x3F8865CFAB1014EB,
    0x3F97146851562D62,
    0x3F95725A8629FF26,
    0x3F85CA2EA0B2BC21,
    0xBF604476EB9D0F0A,
    0xBF8672AAA1BE9F41,
    0xBF8B014A9A5B8A80,
    0xBF82C35A2C06B0FB,
    0xBF6079106BC006CC,
    0x3F7234A23F40B0AF,
    0x3F7ECD167E511382,
    0x3F7B15F78AEA36A5,
    0x3F68C03C32BBCECA,
    0xBF514A8C74E04837,
    0xBF6E5A28CCE7A394,
    0xBF70C84B4DDDDF07,
    0xBF655B00E5A25758,
    0xBF379343E4A8345C,
    0x3F57E80ED3911718,
    0x3F61AE10B1449263,
    0x3F5C54183A5E5AE3,
    0x3F460AA767D9E656,
    0xBF37F505FA3A8133,
    0xBF4E8672039A81DE,
    0xBF4E133870059BF3,
    0xBF40CBFBD3DA3B67,
    0xBEF91F544DAFE333,
    0x3F33C0FD29E4587D,
    0x3F3896F44427D237,
    0x3F30DF9552D0A0BD,
    0x3F142F40B076F3FD,
    0xBF0D8DEC9F0F4FCC,
    0xBF1A3BFFA62F44DA,
    0xBF13AF735F303D6C,
    0xBEFEAB1C1D45608F,
    0x3EB0EDF6BC26F036,
    0x3EDF904EFD322922,
    0x3EC67C6A4C665B75,
    0xBBF6D2A29F5C508F,
];

/// APU_Length_Counter.wiki.
pub const LENGTHS: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14, 12, 16, 24, 18, 48, 20, 96, 22,
    192, 24, 72, 26, 16, 28, 32, 30,
];

/// APU_Pulse.wiki "Duty Cycle Sequences".
pub const DUTY: [[u8; 8]; 4] = [
    [0, 0, 0, 0, 0, 0, 0, 1],
    [0, 0, 0, 0, 0, 0, 1, 1],
    [0, 0, 0, 0, 1, 1, 1, 1],
    [1, 1, 1, 1, 1, 1, 0, 0],
];

/// APU_Triangle.wiki: the 32-step sequence.
pub const TRIANGLE: [u8; 32] = [
    15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
    13, 14, 15,
];

pub const NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
];
/// The letterless RP2A03 of the first Famicoms and every Vs. System board:
/// "Lacks tonal noise mode. Lowest noise period is 2046 instead of 4068. APU
/// Frame Counter not restarted on reset" (CPU_variants.wiki; APU_Noise.wiki
/// l.94). Specification tier: no test ROM here runs on one.
pub const RP2A03_NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 2046,
];
pub const DMC_RATES: [u16; 16] = [
    428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54,
];
pub const PAL_NOISE_PERIODS: [u16; 16] = [
    4, 8, 14, 30, 60, 88, 118, 148, 188, 236, 354, 472, 708, 944, 1890, 3778,
];
pub const PAL_DMC_RATES: [u16; 16] = [
    398, 354, 316, 298, 276, 236, 210, 198, 176, 148, 132, 118, 98, 78, 66, 50,
];

pub const QUARTER: u8 = 1;
pub const HALF: u8 = 2;
pub const IRQ: u8 = 4;
pub const WRAP: u8 = 8;

const STEPS_4: [(u32, u8); 6] = [
    (7457, QUARTER),
    (14913, QUARTER | HALF),
    (22371, QUARTER),
    (29828, IRQ),
    (29829, QUARTER | HALF | IRQ),
    (29830, IRQ | WRAP),
];
const STEPS_5: [(u32, u8); 5] = [
    (7457, QUARTER),
    (14913, QUARTER | HALF),
    (22371, QUARTER),
    (37281, QUARTER | HALF),
    (37282, WRAP),
];
const PAL_STEPS_4: [(u32, u8); 6] = [
    (8313, QUARTER),
    (16627, QUARTER | HALF),
    (24939, QUARTER),
    (33252, IRQ),
    (33253, QUARTER | HALF | IRQ),
    (33254, IRQ | WRAP),
];
const PAL_STEPS_5: [(u32, u8); 5] = [
    (8313, QUARTER),
    (16627, QUARTER | HALF),
    (24939, QUARTER),
    (41565, QUARTER | HALF),
    (41566, WRAP),
];

/// The tables that differ between the RP2A03 and the RP2A07.
#[derive(Clone, Copy, Debug)]
pub struct Tables {
    pub noise_periods: &'static [u16; 16],
    pub dmc_rates: &'static [u16; 16],
    pub steps_4: &'static [(u32, u8)],
    pub steps_5: &'static [(u32, u8)],
    /// $400E's bit 7, the 93-step "tonal" noise, exists (not on the letterless
    /// RP2A03: its shift register always feeds back from bits 0 and 1).
    pub tonal_noise: bool,
    /// The reset button rewrites $4017 and so restarts the frame counter (not
    /// on the letterless RP2A03: CPU_variants.wiki).
    pub frame_reset: bool,
}

pub fn tables(which: ApuTables) -> Tables {
    match which {
        ApuTables::Ntsc => Tables {
            noise_periods: &NOISE_PERIODS,
            dmc_rates: &DMC_RATES,
            steps_4: &STEPS_4,
            steps_5: &STEPS_5,
            tonal_noise: true,
            frame_reset: true,
        },
        ApuTables::Pal => Tables {
            noise_periods: &PAL_NOISE_PERIODS,
            dmc_rates: &PAL_DMC_RATES,
            steps_4: &PAL_STEPS_4,
            steps_5: &PAL_STEPS_5,
            tonal_noise: true,
            frame_reset: true,
        },
        // The letterless RP2A03 ([`RP2A03_NOISE_PERIODS`]).
        ApuTables::Rp2a03 => Tables {
            noise_periods: &RP2A03_NOISE_PERIODS,
            dmc_rates: &DMC_RATES,
            steps_4: &STEPS_4,
            steps_5: &STEPS_5,
            tonal_noise: false,
            frame_reset: false,
        },
    }
}

fn step_event(steps: &[(u32, u8)], cycle: u32) -> u8 {
    for &(at, event) in steps {
        if at == cycle {
            return event;
        }
    }
    0
}

/// APU_Envelope.wiki: a divider and a decay level, clocked on quarter frames.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Envelope {
    pub start: bool,
    pub looping: bool,
    pub constant: bool,
    /// Also the constant volume.
    pub period: u8,
    pub divider: u8,
    pub decay: u8,
}

impl Envelope {
    /// Bits 5-0 of $4000/$4004/$400C.
    pub fn set(&mut self, value: u8) {
        self.looping = value & 0x20 != 0;
        self.constant = value & 0x10 != 0;
        self.period = value & 0x0F;
    }

    pub fn quarter(&mut self) {
        if self.start {
            self.start = false;
            self.decay = 15;
            self.divider = self.period;
        } else if self.divider != 0 {
            self.divider -= 1;
        } else {
            self.divider = self.period;
            if self.decay != 0 {
                self.decay -= 1;
            } else if self.looping {
                self.decay = 15;
            }
        }
    }

    pub fn volume(&self) -> u8 {
        if self.constant {
            self.period
        } else {
            self.decay
        }
    }
}

/// APU_Length_Counter.wiki, with blargg's two races.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct LengthCounter {
    pub value: u8,
    pub halt: bool,
    pub enabled: bool,
    pub new_halt: bool,
    /// A length to load at the end of this cycle; 0: none.
    pub load: u8,
    /// The counter when the load was written.
    pub before: u8,
}

impl LengthCounter {
    pub fn write_halt(&mut self, halt: bool) {
        self.new_halt = halt;
    }

    pub fn write_load(&mut self, index: u8) {
        if self.enabled {
            self.load = LENGTHS[index as usize];
            self.before = self.value;
        }
    }

    pub fn half(&mut self) {
        if self.value != 0 && !self.halt {
            self.value -= 1;
        }
    }

    /// The end of a CPU cycle with a write to this channel.
    pub fn settle(&mut self) {
        if self.load != 0 {
            if self.value == self.before {
                self.value = self.load;
            }
            self.load = 0;
        }
        self.halt = self.new_halt;
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.value = 0;
            self.load = 0;
        }
    }
}

/// APU_Pulse.wiki and APU_Sweep.wiki.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Pulse {
    pub ones_complement: bool,
    pub envelope: Envelope,
    pub length: LengthCounter,
    pub duty: usize,
    pub step: usize,
    pub period: i32,
    pub timer: i32,
    pub sweep_enabled: bool,
    pub sweep_period: u8,
    pub sweep_negate: bool,
    pub sweep_shift: u8,
    pub sweep_divider: u8,
    pub sweep_reload: bool,
    pub target: i32,
    pub output: u8,
}

impl Pulse {
    pub fn new(ones_complement: bool) -> Pulse {
        Pulse {
            ones_complement,
            envelope: Envelope::default(),
            length: LengthCounter::default(),
            duty: 0,
            step: 0,
            period: 0,
            timer: 0,
            sweep_enabled: false,
            sweep_period: 0,
            sweep_negate: false,
            sweep_shift: 0,
            sweep_divider: 0,
            sweep_reload: false,
            target: 0,
            output: 0,
        }
    }

    pub fn write(&mut self, register: u16, value: u8) {
        match register {
            0 => {
                self.duty = (value >> 6) as usize;
                self.envelope.set(value);
                self.length.write_halt(value & 0x20 != 0);
            }
            1 => {
                self.sweep_enabled = value & 0x80 != 0;
                self.sweep_period = (value >> 4) & 7;
                self.sweep_negate = value & 0x08 != 0;
                self.sweep_shift = value & 7;
                self.sweep_reload = true;
            }
            2 => self.period = (self.period & 0x700) | value as i32,
            _ => {
                self.period = (self.period & 0xFF) | ((value as i32 & 7) << 8);
                self.length.write_load(value >> 3);
                self.step = 0;
                self.envelope.start = true;
            }
        }
        self.update_target();
    }

    fn update_target(&mut self) {
        let mut change = self.period >> self.sweep_shift;
        if self.sweep_negate {
            change = -change - self.ones_complement as i32;
        }
        self.target = (self.period + change).max(0);
        self.update_output();
    }

    /// One APU cycle; true when the sequencer stepped while it can be heard.
    pub fn clock_timer(&mut self) -> bool {
        if self.timer != 0 {
            self.timer -= 1;
            return false;
        }
        self.timer = self.period;
        self.step = (self.step + 7) & 7;
        self.period >= 8 && self.length.value > 0
    }

    pub fn half(&mut self) {
        if self.sweep_divider == 0
            && self.sweep_enabled
            && self.sweep_shift != 0
            && self.period >= 8
            && self.target <= 0x7FF
        {
            self.period = self.target;
            self.update_target();
        }
        if self.sweep_divider == 0 || self.sweep_reload {
            self.sweep_divider = self.sweep_period;
            self.sweep_reload = false;
        } else {
            self.sweep_divider -= 1;
        }
    }

    pub fn update_output(&mut self) {
        if self.period < 8 || self.target > 0x7FF || self.length.value == 0 {
            self.output = 0;
        } else {
            self.output = if DUTY[self.duty][self.step] != 0 {
                self.envelope.volume()
            } else {
                0
            };
        }
    }
}

/// APU_Triangle.wiki. The timer counts CPU cycles.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Triangle {
    pub length: LengthCounter,
    pub control: bool,
    pub linear_period: u8,
    pub linear: u8,
    pub linear_reload: bool,
    pub period: i32,
    pub timer: i32,
    pub step: usize,
    pub output: u8,
}

impl Triangle {
    pub fn new() -> Triangle {
        Triangle {
            length: LengthCounter::default(),
            control: false,
            linear_period: 0,
            linear: 0,
            linear_reload: false,
            period: 0,
            timer: 0,
            step: 0,
            output: TRIANGLE[0],
        }
    }

    pub fn write(&mut self, register: u16, value: u8) {
        match register {
            0 => {
                self.control = value & 0x80 != 0;
                self.linear_period = value & 0x7F;
                self.length.write_halt(self.control);
            }
            2 => self.period = (self.period & 0x700) | value as i32,
            3 => {
                self.period = (self.period & 0xFF) | ((value as i32 & 7) << 8);
                self.length.write_load(value >> 3);
                self.linear_reload = true;
            }
            _ => {}
        }
    }

    /// One CPU cycle; true when the sequencer stepped.
    pub fn clock_timer(&mut self) -> bool {
        if self.timer != 0 {
            self.timer -= 1;
            return false;
        }
        self.timer = self.period;
        if self.linear != 0 && self.length.value != 0 {
            self.step = (self.step + 1) & 31;
            self.output = TRIANGLE[self.step];
            return true;
        }
        false
    }

    pub fn quarter(&mut self) {
        if self.linear_reload {
            self.linear = self.linear_period;
        } else if self.linear != 0 {
            self.linear -= 1;
        }
        if !self.control {
            self.linear_reload = false;
        }
    }
}

impl Default for Triangle {
    fn default() -> Self {
        Triangle::new()
    }
}

/// APU_Noise.wiki: a 15-bit LFSR clocked by a timer counting APU cycles.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Noise {
    #[serde(skip, default = "crate::state::live_noise_periods")]
    pub periods: &'static [u16; 16],
    /// $400E's tonal mode exists (configuration: taken from the live tables
    /// when a state loads).
    #[serde(skip, default = "crate::state::live_tonal_noise")]
    pub tonal: bool,
    pub envelope: Envelope,
    pub length: LengthCounter,
    /// The feedback tap: 1, or 6 in periodic mode.
    pub mode_bit: u8,
    pub period: i32,
    pub timer: i32,
    pub shift: u16,
    pub output: u8,
}

impl Noise {
    pub fn new(periods: &'static [u16; 16], tonal: bool) -> Noise {
        Noise {
            periods,
            tonal,
            envelope: Envelope::default(),
            length: LengthCounter::default(),
            mode_bit: 1,
            period: periods[0] as i32 / 2 - 1,
            timer: 0,
            shift: 1,
            output: 0,
        }
    }

    pub fn write(&mut self, register: u16, value: u8) {
        match register {
            0 => {
                self.envelope.set(value);
                self.length.write_halt(value & 0x20 != 0);
            }
            2 => {
                self.mode_bit = if value & 0x80 != 0 && self.tonal {
                    6
                } else {
                    1
                };
                self.period = self.periods[(value & 0x0F) as usize] as i32 / 2 - 1;
            }
            3 => {
                self.length.write_load(value >> 3);
                self.envelope.start = true;
            }
            _ => {}
        }
        self.update_output();
    }

    /// One APU cycle; true when the shift register moved while it can be heard.
    pub fn clock_timer(&mut self) -> bool {
        if self.timer != 0 {
            self.timer -= 1;
            return false;
        }
        self.timer = self.period;
        self.shift = self.shifted();
        self.length.value > 0
    }

    /// The shift register after its next shift.
    #[inline(always)]
    fn shifted(&self) -> u16 {
        let shift = self.shift;
        let feedback = (shift ^ (shift >> self.mode_bit)) & 1;
        (shift >> 1) | (feedback << 14)
    }

    pub fn update_output(&mut self) {
        if self.shift & 1 != 0 || self.length.value == 0 {
            self.output = 0;
        } else {
            self.output = self.envelope.volume();
        }
    }
}

/// APU_DMC.wiki: the memory reader, sample buffer, output unit and IRQ flag.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Dmc {
    #[serde(skip, default = "crate::state::live_dmc_rates")]
    pub rates: &'static [u16; 16],
    pub irq_enabled: bool,
    pub looping: bool,
    pub period: i32,
    pub timer: i32,
    /// The 7-bit output level.
    pub output: u8,
    pub sample_address: u16,
    pub sample_length: u16,
    pub address: u16,
    /// Bytes remaining.
    pub remaining: u16,
    /// The sample buffer; None: empty.
    pub buffer: Option<u8>,
    pub shift: u8,
    /// Bits remaining in the output cycle.
    pub bits: u8,
    pub silence: bool,
    pub irq: bool,
    /// The timer reloaded during the current CPU cycle.
    pub reloaded: bool,
}

impl Dmc {
    pub fn new(rates: &'static [u16; 16]) -> Dmc {
        Dmc {
            rates,
            irq_enabled: false,
            looping: false,
            period: rates[0] as i32 / 2 - 1,
            timer: 0,
            output: 0,
            sample_address: 0xC000,
            sample_length: 1,
            address: 0xC000,
            remaining: 0,
            buffer: None,
            shift: 0,
            bits: 8,
            silence: true,
            irq: false,
            reloaded: false,
        }
    }

    pub fn write(&mut self, register: u16, value: u8) {
        match register {
            0 => {
                self.irq_enabled = value & 0x80 != 0;
                if !self.irq_enabled {
                    self.irq = false;
                }
                self.looping = value & 0x40 != 0;
                self.period = self.rates[(value & 0x0F) as usize] as i32 / 2 - 1;
                if self.reloaded {
                    self.timer = self.period;
                }
            }
            1 => self.output = value & 0x7F,
            2 => self.sample_address = 0xC000 | ((value as u16) << 6),
            _ => self.sample_length = ((value as u16) << 4) | 1,
        }
    }

    pub fn restart(&mut self) {
        self.address = self.sample_address;
        self.remaining = self.sample_length;
    }

    /// One APU cycle; true when the sample buffer was just emptied into the shifter.
    pub fn clock_timer(&mut self) -> bool {
        if self.timer != 0 {
            self.timer -= 1;
            return false;
        }
        self.timer = self.period;
        self.reloaded = true;
        if !self.silence {
            let level = self.output;
            if self.shift & 1 != 0 {
                if level <= 125 {
                    self.output = level + 2;
                }
            } else if level >= 2 {
                self.output = level - 2;
            }
        }
        self.shift >>= 1;
        self.bits -= 1;
        if self.bits != 0 {
            return false;
        }
        self.bits = 8;
        match self.buffer.take() {
            None => {
                self.silence = true;
                false
            }
            Some(buffer) => {
                self.silence = false;
                self.shift = buffer;
                true
            }
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Apu {
    #[serde(skip, default = "crate::state::live_tables")]
    pub tables: Tables,
    /// Whether the current CPU cycle is an APU put; clock() flips it first.
    pub put: bool,
    pub pulse1: Pulse,
    pub pulse2: Pulse,
    pub triangle: Triangle,
    pub noise: Noise,
    pub dmc: Dmc,
    pub frame_irq: bool,
    frame_irq_clear: bool,
    pub irq: bool,
    pub mode5: bool,
    pub inhibit: bool,
    pub frame_cycle: u32,
    pub pending_frame_write: Option<u8>,
    pub pending_delay: u32,
    pub last_frame_write: u8,
    pub dmc_request: bool,
    load_countdown: u32,
    enable_hold: u32,
    reload_waiting: bool,
    pub dmc_abort: bool,
    apu_cycle: i64,
    stopped_in: i64,
    pub unexpected_reload: bool,
    empty_end: i64,
    pub late_stop: bool,
    late_reload: bool,
    ending: u32,
    /// Length counters written this cycle (bits: pulse 1, pulse 2, triangle, noise).
    unsettled: u8,
    cpu_hz: i64,
    sample_rate: i64,
    box_rate: i64,
    taps: Vec<f64>,
    level: f64,
    level_dirty: bool,
    /// A cartridge's expansion sound level, summed every cycle.
    pub expansion: f64,
    accumulated: f64,
    accumulated_cycles: i64,
    phase: i64,
    samples: Vec<f64>,
    history: Vec<f64>,
    /// A run of frame-counter cycles with no step in them, for one mode:
    /// (mode5, first, end), cycles first..end (fork cache: the step tables
    /// never change, so a run found once stays true; empty until found).
    #[serde(skip)]
    quiet: (bool, u32, u32),
    /// (Turbo.) The first outputs `take_samples` will return, computed ahead
    /// (`filter_ahead`) from `history` and `samples` as they stand; neither is
    /// changed, so a save state does not see it (and one loaded starts empty).
    #[serde(skip)]
    filtered: Vec<f64>,
    /// (Turbo, step 22.) A cache.
    #[serde(skip)]
    mixer: Mixer,
}

/// (Turbo, step 22.) blargg's formula for the pulses' part of the level, by the sum of
/// their outputs (0 to 30): worked out by the compiler, in the same IEEE arithmetic.
const PULSES: [f64; 32] = {
    let mut table = [0.0; 32];
    let mut pulses = 1;
    while pulses < 32 {
        table[pulses] = 95.88 / (8128.0 / pulses as f64 + 100.0);
        pulses += 1;
    }
    table
};

/// (Turbo, step 22.) The other three channels' part of the level as last worked out for
/// each triangle and noise output (0 to 15), and the DMC output it was worked out for:
/// the ARM11's three double divisions are only made for a level not met before.
struct Mixer {
    levels: Box<[f64; 256]>,
    /// (The DMC's output is 0 to 127.)
    dmc: Box<[u8; 256]>,
}

impl Default for Mixer {
    fn default() -> Mixer {
        Mixer {
            levels: Box::new([0.0; 256]),
            dmc: Box::new([u8::MAX; 256]),
        }
    }
}

impl Mixer {
    #[inline(always)]
    fn tnd(&mut self, triangle: u8, noise: u8, dmc: u8) -> f64 {
        let at = ((noise as usize & 15) << 4) | (triangle as usize & 15);
        if self.dmc[at] != dmc {
            self.dmc[at] = dmc;
            self.levels[at] = Self::tnd_level(triangle, noise, dmc);
        }
        self.levels[at]
    }

    #[inline(never)]
    fn tnd_level(triangle: u8, noise: u8, dmc: u8) -> f64 {
        let tnd =
            triangle as f64 / 8227.0 + noise as f64 / 12241.0 + dmc as f64 / 22638.0;
        if tnd != 0.0 {
            159.79 / (1.0 / tnd + 100.0)
        } else {
            0.0
        }
    }
}

impl Apu {
    pub fn new(
        put_first: bool,
        sample_rate: i64,
        which: ApuTables,
        unexpected_reload: bool,
        late_stop: bool,
    ) -> Apu {
        let tables = tables(which);
        let mut apu = Apu {
            tables,
            put: !put_first,
            pulse1: Pulse::new(true),
            pulse2: Pulse::new(false),
            triangle: Triangle::new(),
            noise: Noise::new(tables.noise_periods, tables.tonal_noise),
            dmc: Dmc::new(tables.dmc_rates),
            frame_irq: false,
            frame_irq_clear: false,
            irq: false,
            mode5: false,
            inhibit: false,
            frame_cycle: 0,
            pending_frame_write: None,
            pending_delay: 0,
            last_frame_write: 0x00,
            dmc_request: false,
            load_countdown: 0,
            enable_hold: 0,
            reload_waiting: false,
            dmc_abort: false,
            apu_cycle: 0,
            stopped_in: -2,
            unexpected_reload,
            empty_end: -2,
            late_stop,
            late_reload: late_stop && unexpected_reload,
            ending: 0,
            unsettled: 0,
            cpu_hz: 1_789_773,
            sample_rate: 0,
            box_rate: 0,
            taps: Vec::new(),
            level: 0.0,
            level_dirty: true,
            expansion: 0.0,
            accumulated: 0.0,
            accumulated_cycles: 0,
            phase: 0,
            samples: Vec::new(),
            history: vec![0.0; TAPS - 1],
            quiet: (false, 0, 0),
            filtered: Vec::new(),
            mixer: Mixer::default(),
        };
        apu.set_sample_rate(sample_rate);
        apu
    }

    /// The host rate [`Apu::take_samples`] delivers.
    pub fn sample_rate(&self) -> i64 {
        self.sample_rate
    }

    pub fn set_sample_rate(&mut self, rate: i64) {
        self.sample_rate = rate;
        self.box_rate = rate * OVERSAMPLE as i64;
        let mut taps = if rate == 44_100 {
            TAPS_44100.iter().map(|&b| f64::from_bits(b)).collect()
        } else {
            lowpass_taps(
                20_000.0f64.min(0.45 * rate as f64),
                self.box_rate as f64,
                TAPS,
            )
        };
        taps.reverse();
        self.taps = taps;
        self.filtered.clear();
    }

    pub fn set_cpu_rate(&mut self, cpu_hz: f64) {
        self.cpu_hz = cpu_hz.round_ties_even() as i64;
    }

    /// Power: $4015 = 0; $4017 as if $00 were written just before the CPU starts.
    pub fn power(&mut self) {
        self.write(0x4015, 0);
        self.apply_frame_write(0x00);
    }

    /// Reset: $4015 = 0, the frame IRQ flag cleared, $4017 rewritten with its last value.
    pub fn reset(&mut self) {
        self.write(0x4015, 0);
        self.frame_irq = false;
        if self.tables.frame_reset {
            let last = self.last_frame_write;
            self.write(0x4017, last);
        }
    }

    // -- the clock ---------------------------------------------------------

    /// One CPU cycle.
    ///
    /// (Fork: always inlined. The board's CPU cycle was this function's one
    /// caller until the PlayChoice-10's `Board::idle_cycle` became a second. The
    /// merge cost x0.989 and, run again, x0.985 on the 32-byte layout (an A/A run
    /// there: x1.003); with this and `idle_cycle` cold, x0.995. HYPOTHESIS: a
    /// second caller cost this function the inliner's one-caller bonus at the hot
    /// site; the assembly was not compared. README, the PlayChoice-10's merge.)
    #[inline(always)]
    pub fn clock(&mut self) {
        self.put = !self.put;
        let put = self.put;
        self.dmc.reloaded = false;
        if self.frame_irq_clear && !put {
            self.frame_irq_clear = false;
            self.frame_irq = false;
            self.update_irq();
        }
        if self.enable_hold != 0 {
            self.enable_hold -= 1;
            if self.enable_hold == 0 && self.reload_waiting {
                self.reload_waiting = false;
                if self.dmc.buffer.is_none() && self.dmc.remaining != 0 {
                    self.dmc_request = true;
                }
            }
        }
        if self.ending != 0 {
            self.ending -= 1;
        }
        if self.load_countdown != 0 {
            self.load_countdown -= 1;
            if self.load_countdown == 0 && self.dmc.buffer.is_none() && self.dmc.remaining != 0 {
                self.dmc_request = true;
            }
        }
        self.clock_frame_counter();
        if self.unsettled != 0 {
            let unsettled = self.unsettled;
            if unsettled & 1 != 0 {
                self.pulse1.length.settle();
            }
            if unsettled & 2 != 0 {
                self.pulse2.length.settle();
            }
            if unsettled & 4 != 0 {
                self.triangle.length.settle();
            }
            if unsettled & 8 != 0 {
                self.noise.length.settle();
            }
            self.unsettled = 0;
            self.level_dirty = true;
        }
        if self.triangle.clock_timer() {
            self.level_dirty = true;
        }
        if !put {
            let p1 = self.pulse1.clock_timer();
            let p2 = self.pulse2.clock_timer();
            let n = self.noise.clock_timer();
            if p1 | p2 | n {
                self.level_dirty = true;
            }
            self.apu_cycle += 1;
            if self.dmc.timer == 0 && !self.dmc.silence {
                self.level_dirty = true;
            }
            if self.dmc.clock_timer() {
                if self.dmc.remaining != 0 {
                    if self.enable_hold != 0 {
                        self.reload_waiting = true;
                    } else {
                        self.dmc_request = true;
                    }
                } else if self.late_reload && self.stopped_in == self.apu_cycle {
                    self.dmc_request = true;
                } else if self.stopped_in == self.apu_cycle - 1 {
                    self.dmc_abort = true;
                }
            } else if self.dmc.reloaded
                && self.dmc.bits == 8
                && self.dmc.buffer.is_none()
                && self.dmc.remaining != 0
            {
                self.empty_end = self.apu_cycle;
            }
        }
        if self.level_dirty {
            self.level = self.mix();
        }
        self.accumulated += self.level + self.expansion;
        self.accumulated_cycles += 1;
        self.phase += self.box_rate;
        if self.phase >= self.cpu_hz {
            self.phase -= self.cpu_hz;
            self.samples
                .push(self.accumulated / self.accumulated_cycles as f64);
            self.accumulated = 0.0;
            self.accumulated_cycles = 0;
        }
    }

    /// (Turbo.) How many of the next clocks are sure to change nothing the board
    /// samples between APU register accesses: the IRQ output, the DMC's DMA
    /// request and abort. Zero unless the DMC is idle (no bytes left, its last
    /// stop not recent, nothing pending) or has a byte in hand (`dmc_quiet`), no
    /// countdown runs (a $4017 write, the
    /// frame IRQ's clear, the DMC's enable hold and reload, length settling) and
    /// the frame counter's quiet window (`quiet`, no step in it) holds them. A
    /// board may count such clocks and run them later, in order: the same clocks,
    /// the same sums, only later.
    pub fn quiet_clocks(&self) -> u32 {
        if self.pending_frame_write.is_some()
            || self.frame_irq_clear
            || self.enable_hold != 0
            || self.ending != 0
            || self.load_countdown != 0
            || self.unsettled != 0
            || self.dmc_request
            || self.dmc_abort
            || self.reload_waiting
            // The DMC's timer may still request or abort a cycle or two after a
            // stop (clock: `stopped_in`); well after it, it cannot.
            || self.stopped_in + 4 >= self.apu_cycle
        {
            return 0;
        }
        let (mode5, first, end) = self.quiet;
        let next = self.frame_cycle + 1;
        if mode5 != self.mode5 || next < first || next >= end {
            return 0;
        }
        (end - next).min(self.dmc_quiet())
    }

    /// (Turbo, step 23.) How many of the next clocks come before the DMC, with bytes
    /// left, does more than play the bits it has: before its timer fires for the last of
    /// them, when the buffer moves to the shifter and the next byte is asked for
    /// (`clock`). Its timer fires after `timer` more of its clocks (every other one,
    /// `run_quiet_events`), then every `period` + 1. None when the buffer is empty: a
    /// byte is on its way or the empty shifter's end counts.
    #[inline(always)]
    fn dmc_quiet(&self) -> u32 {
        let dmc = &self.dmc;
        if dmc.remaining == 0 {
            return u32::MAX;
        }
        if dmc.buffer.is_none() {
            return 0;
        }
        let before = dmc.timer as u32 + (dmc.bits as u32 - 1) * (dmc.period as u32 + 1);
        // Its clocks are 1, 3, .. from now if `put` is true, else 2, 4, ..: the firing
        // is on clock 2 * before + 1, or one later.
        2 * before + if self.put { 0 } else { 1 }
    }

    /// (Turbo.) `n` clocks, each as `clock` does it, where `quiet_clocks` said at
    /// least `n` are quiet: every test `clock` makes that a quiet clock fails is
    /// left out (the $4017 write, the frame IRQ's clear, the DMC's hold, reload,
    /// ending and stop, length settling, the frame counter's step: it is inside
    /// its quiet window, so only its count moves; the DMC's timer still runs, and
    /// with no bytes left and its stop long past it can neither request nor
    /// abort). The timers, the mix and the running sum are `clock`'s, in order.
    pub fn run_quiet(&mut self, n: u32) {
        debug_assert!(n <= self.quiet_clocks());
        #[cfg(feature = "ablation")]
        let events_off = crate::ablation::NO_APU_SKIP.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(feature = "ablation"))]
        let events_off = false;
        // (More than one sample a clock, or none at all: no host asks for it.)
        if events_off || !(1..self.cpu_hz).contains(&self.box_rate) || self.cpu_hz > 1 << 24 {
            self.run_quiet_clocks(n);
        } else {
            self.run_quiet_events(n);
        }
    }

    /// (Turbo, step 22.) `run_quiet_clocks` from one event to the next: a timer firing or
    /// a sample falling due. A quiet stretch changes nothing but the timers and what they
    /// move, so when each fires is known from the start: a timer at t fires on clock
    /// t + 1 (the triangle's) or on the t + 1st of the clocks the slow channels have
    /// (every other one: clock 1, 3, .. if `put` is true now, else 2, 4, ..), and then
    /// every period + 1 of them. A channel that cannot be heard all through (its length
    /// or period, or its volume 0: none of them changes here) makes no event: its output
    /// stays 0 (the triangle's as it is) and what it did meanwhile is worked out at the
    /// end. The level only depends on the four outputs, so it is asked for only when one
    /// has changed (`Mixer`); it is added to the sum once a clock, in order.
    fn run_quiet_events(&mut self, n: u32) {
        const NEVER: u32 = u32::MAX;
        if n == 0 {
            return;
        }
        if self.level_dirty {
            self.level = self.mix();
        }
        let first = if self.put { 1 } else { 2 };
        // How often a timer fires in clocks 1 to n, if first at `at`, then every `every`.
        let fires = |at: u32, every: u32| {
            if at > n {
                0
            } else {
                (n - at) / every + 1
            }
        };
        // What a timer that next fires at `at` holds after clock n: the clocks its
        // channel has in n + 1 .. at - 1.
        let slow_first = if (n ^ first) & 1 == 0 { n + 2 } else { n + 1 };
        let slow_timer = |at: u32| ((at - slow_first) / 2) as i32;
        let slow = |timer: i32| first + 2 * timer as u32;

        let tri_every = self.triangle.period as u32 + 1;
        let mut tri_at = self.triangle.timer as u32 + 1;
        let tri_heard = self.triangle.linear != 0 && self.triangle.length.value != 0;
        let heard = |pulse: &Pulse| {
            pulse.period >= 8
                && pulse.target <= 0x7FF
                && pulse.length.value > 0
                && pulse.envelope.volume() != 0
        };
        let p1_every = 2 * (self.pulse1.period as u32 + 1);
        let mut p1_at = slow(self.pulse1.timer);
        let p1_heard = heard(&self.pulse1);
        let p2_every = 2 * (self.pulse2.period as u32 + 1);
        let mut p2_at = slow(self.pulse2.timer);
        let p2_heard = heard(&self.pulse2);
        let noise_every = 2 * (self.noise.period as u32 + 1);
        let mut noise_at = slow(self.noise.timer);
        let noise_heard = self.noise.length.value > 0 && self.noise.envelope.volume() != 0;
        let mut dmc_at = slow(self.dmc.timer);
        let mut dmc_last = 0;

        let (hz, rate) = (self.cpu_hz as u32, self.box_rate as u32);
        let mut phase = self.phase as u32;
        // The first clock k with phase + k * rate >= hz. After a sample phase < rate,
        // so then it is hz / rate, or one more.
        let least = hz / rate;
        let mut sample_at = hz.saturating_sub(phase).div_ceil(rate).max(1);
        // The clock `phase` is of.
        let mut phase_at = 0;

        let mut now = 0;
        let mut sum = self.accumulated;
        let mut summed = self.accumulated_cycles as u32;
        let mut add = self.level + self.expansion;
        let hidden = |heard: bool, at: u32| if heard { at } else { NEVER };
        loop {
            let next = sample_at
                .min(dmc_at)
                .min(hidden(tri_heard, tri_at))
                .min(hidden(p1_heard, p1_at))
                .min(hidden(p2_heard, p2_at))
                .min(hidden(noise_heard, noise_at));
            let quiet = next.min(n + 1) - 1 - now;
            for _ in 0..quiet {
                sum += add;
            }
            summed += quiet;
            if next > n {
                break;
            }
            now = next;
            let mut changed = false;
            if tri_heard && tri_at == now {
                tri_at += tri_every;
                self.triangle.step = (self.triangle.step + 1) & 31;
                self.triangle.output = TRIANGLE[self.triangle.step];
                changed = true;
            }
            if p1_heard && p1_at == now {
                p1_at += p1_every;
                self.pulse1.step = (self.pulse1.step + 7) & 7;
                let before = self.pulse1.output;
                self.pulse1.update_output();
                changed |= self.pulse1.output != before;
            }
            if p2_heard && p2_at == now {
                p2_at += p2_every;
                self.pulse2.step = (self.pulse2.step + 7) & 7;
                let before = self.pulse2.output;
                self.pulse2.update_output();
                changed |= self.pulse2.output != before;
            }
            if noise_heard && noise_at == now {
                noise_at += noise_every;
                self.noise.shift = self.noise.shifted();
                let before = self.noise.output;
                self.noise.update_output();
                changed |= self.noise.output != before;
            }
            if dmc_at == now {
                let before = self.dmc.output;
                self.dmc.timer = 0;
                self.dmc.clock_timer();
                dmc_last = now;
                dmc_at += 2 * (self.dmc.timer as u32 + 1);
                changed |= self.dmc.output != before;
            }
            if changed {
                self.level = self.mixed();
                add = self.level + self.expansion;
            }
            sum += add;
            summed += 1;
            if sample_at == now {
                self.samples.push(sum / summed as f64);
                (sum, summed) = (0.0, 0);
                phase = phase + (now - phase_at) * rate - hz;
                phase_at = now;
                sample_at += least + (phase + least * rate < hz) as u32;
            }
        }
        self.accumulated = sum;
        self.accumulated_cycles = summed as i64;
        self.phase = (phase + (n - phase_at) * rate) as i64;

        // The channels not heard; then every timer as clock n leaves it.
        if !tri_heard {
            tri_at += fires(tri_at, tri_every) * tri_every;
        }
        self.triangle.timer = (tri_at - n - 1) as i32;
        for (pulse, heard, at, every) in [
            (&mut self.pulse1, p1_heard, p1_at, p1_every),
            (&mut self.pulse2, p2_heard, p2_at, p2_every),
        ] {
            let mut at = at;
            if !heard {
                let times = fires(at, every);
                at += times * every;
                pulse.step = (pulse.step + 7 * (times as usize & 7)) & 7;
            }
            pulse.timer = slow_timer(at);
        }
        if !noise_heard {
            let times = fires(noise_at, noise_every);
            noise_at += times * noise_every;
            for _ in 0..times {
                self.noise.shift = self.noise.shifted();
            }
        }
        self.noise.timer = slow_timer(noise_at);
        self.dmc.timer = slow_timer(dmc_at);
        self.dmc.reloaded = dmc_last == n;
        self.frame_cycle += n;
        // The slow channels' clocks: 1, 3, .. or 2, 4, .. up to n.
        self.apu_cycle += ((n + 2 - first) / 2) as i64;
        if n & 1 != 0 {
            self.put = !self.put;
        }
    }

    /// (Turbo.) `run_quiet` a clock at a time, but for the stretches between timers.
    fn run_quiet_clocks(&mut self, n: u32) {
        let mut left = n;
        while left > 0 {
            // Turbo: the stretch before the next timer fires or sample is due, at once.
            #[cfg(feature = "ablation")]
            let skip_off = crate::ablation::NO_APU_SKIP.load(std::sync::atomic::Ordering::Relaxed);
            #[cfg(not(feature = "ablation"))]
            let skip_off = false;
            if !self.level_dirty && !skip_off {
                let free = self.quiet_free(left);
                if free > 0 {
                    self.skip_quiet(free);
                    left -= free;
                    if left == 0 {
                        break;
                    }
                }
            }
            left -= 1;
            self.put = !self.put;
            let put = self.put;
            self.dmc.reloaded = false;
            self.frame_cycle += 1;
            if self.triangle.clock_timer() {
                self.level_dirty = true;
            }
            if !put {
                let p1 = self.pulse1.clock_timer();
                let p2 = self.pulse2.clock_timer();
                let n = self.noise.clock_timer();
                if p1 | p2 | n {
                    self.level_dirty = true;
                }
                self.apu_cycle += 1;
                if self.dmc.timer == 0 && !self.dmc.silence {
                    self.level_dirty = true;
                }
                self.dmc.clock_timer();
            }
            if self.level_dirty {
                self.level = self.mix();
            }
            self.accumulated += self.level + self.expansion;
            self.accumulated_cycles += 1;
            self.phase += self.box_rate;
            if self.phase >= self.cpu_hz {
                self.phase -= self.cpu_hz;
                self.samples
                    .push(self.accumulated / self.accumulated_cycles as f64);
                self.accumulated = 0.0;
                self.accumulated_cycles = 0;
            }
        }
    }

    /// Turbo: of the next `left` quiet clocks, how many come before the first that
    /// does more than count (`run_quiet`'s body): one where a timer is at 0 (the
    /// triangle's is clocked every cycle, the others' on the cycles `put` turns
    /// false, the first of them cycle 1 if `put` is now true, else cycle 2), or the
    /// one where a sample falls due (`phase` reaches `cpu_hz`). The level is clean.
    #[inline(always)]
    fn quiet_free(&self, left: u32) -> u32 {
        let mut free = left as i64;
        free = free.min(self.triangle.timer as i64);
        let first = if self.put { 1 } else { 2 };
        let slow = self
            .pulse1
            .timer
            .min(self.pulse2.timer)
            .min(self.noise.timer)
            .min(self.dmc.timer) as i64;
        free = free.min(first + 2 * slow - 1);
        // A sample falls due on the first clock k with phase + k * box_rate >=
        // cpu_hz. Only when this stretch would reach it is k worked out, by a
        // 32-bit division (the ARM11 divides in software, 64-bit dearest).
        if self.box_rate > 0 && free > 0 && self.phase + free * self.box_rate >= self.cpu_hz {
            let gap = (self.cpu_hz - self.phase).max(0) as u32;
            let rate = self.box_rate as u32;
            let due = gap.div_ceil(rate) as i64;
            free = free.min(due - 1);
        }
        free.max(0) as u32
    }

    /// Turbo: `m` quiet clocks on which no timer fires and no sample falls due,
    /// as `run_quiet`'s body does them: the phase flipped each, the timers counted
    /// down, the level (clean, unchanged) added to the sum once per clock, in order.
    #[inline(always)]
    fn skip_quiet(&mut self, m: u32) {
        let m64 = m as i64;
        // The slow channels' clocks among the m: on cycles 1, 3, .. if put is true now.
        let clocked = if self.put { m.div_ceil(2) } else { m / 2 } as i32;
        if m & 1 != 0 {
            self.put = !self.put;
        }
        self.dmc.reloaded = false;
        self.frame_cycle += m;
        self.triangle.timer -= m as i32;
        self.pulse1.timer -= clocked;
        self.pulse2.timer -= clocked;
        self.noise.timer -= clocked;
        self.dmc.timer -= clocked;
        self.apu_cycle += clocked as i64;
        let add = self.level + self.expansion;
        for _ in 0..m {
            self.accumulated += add;
        }
        self.accumulated_cycles += m64;
        self.phase += m64 * self.box_rate;
    }

    fn clock_frame_counter(&mut self) {
        if let Some(value) = self.pending_frame_write {
            self.pending_delay -= 1;
            if self.pending_delay == 0 {
                self.apply_frame_write(value);
                self.pending_frame_write = None;
                return;
            }
        }
        let cycle = self.frame_cycle + 1;
        self.frame_cycle = cycle;
        let (mode5, first, end) = self.quiet;
        if mode5 == self.mode5 && first <= cycle && cycle < end {
            return;
        }
        let steps = if self.mode5 {
            self.tables.steps_5
        } else {
            self.tables.steps_4
        };
        let event = step_event(steps, cycle);
        // The next step after this cycle (the tables are in order): none
        // falls in cycle + 1 .. next.
        let next = steps
            .iter()
            .map(|&(at, _)| at)
            .find(|&at| at > cycle)
            .unwrap_or(u32::MAX);
        self.quiet = (self.mode5, cycle + 1, next);
        if event != 0 {
            if event & IRQ != 0 {
                self.frame_irq = !(event & WRAP != 0 && self.inhibit);
                self.update_irq();
            }
            if event & QUARTER != 0 {
                self.quarter_frame();
            }
            if event & HALF != 0 {
                self.half_frame();
            }
            if event & WRAP != 0 {
                self.frame_cycle = 0;
            }
        }
    }

    fn quarter_frame(&mut self) {
        self.pulse1.envelope.quarter();
        self.pulse2.envelope.quarter();
        self.noise.envelope.quarter();
        self.triangle.quarter();
        self.level_dirty = true;
    }

    fn half_frame(&mut self) {
        self.pulse1.length.half();
        self.pulse2.length.half();
        self.triangle.length.half();
        self.noise.length.half();
        self.pulse1.half();
        self.pulse2.half();
        self.level_dirty = true;
    }

    fn apply_frame_write(&mut self, value: u8) {
        self.mode5 = value & 0x80 != 0;
        self.frame_cycle = 0;
        if self.mode5 {
            self.quarter_frame();
            self.half_frame();
        }
    }

    // -- the mixer ---------------------------------------------------------

    /// APU_Mixer.wiki, blargg's formula: 0.0 to about 1.0.
    fn mix(&mut self) -> f64 {
        self.level_dirty = false;
        self.pulse1.update_output();
        self.pulse2.update_output();
        self.noise.update_output();
        self.mixed()
    }

    /// The level of the channels' outputs as they stand: the pulses' part, and the other
    /// three's, if that is not 0, added to it.
    #[inline(always)]
    fn mixed(&mut self) -> f64 {
        let pulses = PULSES[(self.pulse1.output + self.pulse2.output) as usize & 31];
        pulses
            + self
                .mixer
                .tnd(self.triangle.output, self.noise.output, self.dmc.output)
    }

    /// The box filter's samples since the last call, before the low-pass
    /// (the lockstep gate's view of the mixer).
    pub fn boxed(&self) -> &[f64] {
        &self.samples
    }

    /// The mixer's output since the last call, at the sample rate.
    pub fn take_samples(&mut self) -> Vec<f64> {
        let boxed = std::mem::take(&mut self.samples);
        let keep = boxed.len() - boxed.len() % OVERSAMPLE;
        if keep < boxed.len() {
            self.samples = boxed[keep..].to_vec();
        }
        let mut window = std::mem::take(&mut self.history);
        window.extend_from_slice(&boxed[..keep]);
        let span = self.taps.len();
        // Turbo: the outputs filter_ahead computed, then the rest as before.
        let mut out = std::mem::take(&mut self.filtered);
        let mut end = span - 1 + OVERSAMPLE * (out.len() + 1);
        while end <= window.len() {
            let mut total = 0.0;
            for (tap, x) in self.taps.iter().zip(&window[end - span..end]) {
                total += tap * x;
            }
            out.push(total);
            end += OVERSAMPLE;
        }
        self.history = window[window.len() - (span - 1)..].to_vec();
        out
    }

    /// (Turbo.) Up to `max` more of the outputs the next `take_samples` will
    /// return, computed now, from the samples so far: each output only reads
    /// `history` and `samples` (output k, of the window `history` then
    /// `samples`, the taps over its `span` values ending at `span - 1 +
    /// OVERSAMPLE * (k + 1)`), the same products summed in the same order.
    /// True if it computed any.
    pub fn filter_ahead(&mut self, max: usize) -> bool {
        let span = self.taps.len();
        let h = self.history.len();
        let complete = self.samples.len() - self.samples.len() % OVERSAMPLE;
        let mut did = false;
        for _ in 0..max {
            let end = span - 1 + OVERSAMPLE * (self.filtered.len() + 1);
            if end > h + complete {
                break;
            }
            let start = end - span;
            // The taps that fall on history, then those on samples (end > h).
            let split = h.saturating_sub(start).min(span);
            let from = start.min(h);
            let mut total = 0.0;
            for (tap, x) in self.taps[..split]
                .iter()
                .zip(&self.history[from..from + split])
            {
                total += tap * x;
            }
            for (tap, x) in self.taps[split..]
                .iter()
                .zip(&self.samples[start + split - h..end - h])
            {
                total += tap * x;
            }
            self.filtered.push(total);
            did = true;
        }
        did
    }

    // -- the DMC's DMA -----------------------------------------------------

    pub fn dmc_address(&self) -> u16 {
        self.dmc.address
    }

    /// The DMA's byte arrives: fill the buffer, advance the reader.
    pub fn dmc_fill(&mut self, value: u8) {
        self.dmc_request = false;
        let late = self.unexpected_reload
            && !self.late_stop
            && self.empty_end == self.apu_cycle
            && self.dmc.buffer.is_none();
        let dmc = &mut self.dmc;
        if late {
            self.empty_end = -2;
            dmc.shift = value;
            dmc.silence = false;
            self.dmc_request = true;
        } else {
            dmc.buffer = Some(value);
        }
        dmc.address = dmc.address.wrapping_add(1);
        if dmc.address == 0 {
            dmc.address = 0x8000;
        }
        if dmc.remaining == 0 {
            return;
        }
        dmc.remaining -= 1;
        if dmc.remaining == 0 {
            if dmc.looping {
                dmc.restart();
                return;
            }
            self.stopped_in = self.apu_cycle + self.late_stop as i64;
            if self.late_stop {
                self.ending = 3;
            }
            if dmc.irq_enabled {
                dmc.irq = true;
                self.irq = true;
            }
        }
    }

    // -- registers ---------------------------------------------------------

    pub fn write(&mut self, address: u16, value: u8) {
        let register = address & 3;
        if address < 0x4004 {
            self.pulse1.write(register, value);
            if register == 0 || register == 3 {
                self.unsettled |= 1;
            }
        } else if address < 0x4008 {
            self.pulse2.write(register, value);
            if register == 0 || register == 3 {
                self.unsettled |= 2;
            }
        } else if address < 0x400C {
            self.triangle.write(register, value);
            if register == 0 || register == 3 {
                self.unsettled |= 4;
            }
        } else if address < 0x4010 {
            self.noise.write(register, value);
            if register == 0 || register == 3 {
                self.unsettled |= 8;
            }
        } else if address < 0x4014 {
            self.dmc.write(register, value);
        } else if address == 0x4015 {
            self.write_status(value);
        } else if address == 0x4017 {
            self.last_frame_write = value;
            self.inhibit = value & 0x40 != 0;
            if self.inhibit {
                self.frame_irq = false;
            }
            self.pending_frame_write = Some(value);
            self.pending_delay = if self.put { 3 } else { 4 };
        }
        self.level_dirty = true;
        self.update_irq();
    }

    fn write_status(&mut self, value: u8) {
        self.pulse1.length.set_enabled(value & 1 != 0);
        self.pulse2.length.set_enabled(value & 2 != 0);
        self.triangle.length.set_enabled(value & 4 != 0);
        self.noise.length.set_enabled(value & 8 != 0);
        self.dmc.irq = false;
        if value & 0x10 == 0 {
            if self.dmc.remaining != 0 {
                self.stopped_in = self.apu_cycle;
            }
            self.dmc.remaining = 0;
            self.ending = 0;
            self.load_countdown = 0;
        } else if self.dmc.remaining == 0 {
            self.dmc.restart();
            self.enable_hold = 2;
            if self.dmc.buffer.is_none() {
                self.load_countdown = if self.put { 2 } else { 3 };
            }
        }
    }

    /// $4015: DMC IRQ, frame IRQ, DMC active, length > 0; clears the frame IRQ flag.
    pub fn read_status(&mut self) -> u8 {
        let value = ((self.dmc.irq as u8) << 7)
            | ((self.frame_irq as u8) << 6)
            | (((self.dmc.remaining > 0 || self.ending > 0) as u8) << 4)
            | ((self.noise.length.value > 0) as u8) << 3
            | ((self.triangle.length.value > 0) as u8) << 2
            | ((self.pulse2.length.value > 0) as u8) << 1
            | (self.pulse1.length.value > 0) as u8;
        self.frame_irq_clear = true;
        value
    }

    fn update_irq(&mut self) {
        self.irq = self.dmc.irq || (self.frame_irq && !self.inhibit);
    }
}

/// The console's filters after the DAC, **fitted** (`apu.AnalogueStage`).
#[derive(serde::Serialize, serde::Deserialize)]
pub struct AnalogueStage {
    highs: Vec<f64>,
    high_state: Vec<(f64, f64)>,
    low: Option<f64>,
    low_out: f64,
}

impl AnalogueStage {
    pub fn new(sample_rate: i64, high_passes: &[f64], low_pass: Option<f64>) -> AnalogueStage {
        let dt = 1.0 / sample_rate as f64;
        let highs = high_passes
            .iter()
            .map(|&f| {
                let rc = 1.0 / (2.0 * PI * f);
                rc / (rc + dt)
            })
            .collect();
        AnalogueStage {
            highs,
            high_state: vec![(0.0, 0.0); high_passes.len()],
            low: low_pass.map(|f| dt / (1.0 / (2.0 * PI * f) + dt)),
            low_out: 0.0,
        }
    }

    pub fn process(&mut self, samples: &[f64]) -> Vec<f64> {
        let mut out = Vec::with_capacity(samples.len());
        for &sample in samples {
            let mut x = sample;
            if let Some(low) = self.low {
                self.low_out += low * (x - self.low_out);
                x = self.low_out;
            }
            for (i, &alpha) in self.highs.iter().enumerate() {
                let (last_in, last_out) = self.high_state[i];
                let y = alpha * (last_out + x - last_in);
                self.high_state[i] = (x, y);
                x = y;
            }
            out.push(x);
        }
        out
    }
}

#[cfg(test)]
mod taps_table_tests {
    use super::*;

    /// (Turbo, step 22.) `run_quiet` leaves everything as `clock` does, on random
    /// channels and stretches: every state byte and every sample's bits.
    #[test]
    fn run_quiet_is_clock() {
        fn below(x: &mut u32, limit: u32) -> u32 {
            *x ^= *x << 13;
            *x ^= *x >> 17;
            *x ^= *x << 5;
            (*x >> 4) % limit
        }
        // Channels in any state, then clocks enough for writes to settle.
        let channels = |seed: u32| {
            let mut x = seed;
            let mut random = |limit: u32| below(&mut x, limit);
            let mut apu = Apu::new(random(2) != 0, 44_100, ApuTables::Ntsc, false, false);
            // Any registers, then clocks to settle and get past the frame counter's reset.
            let periods = [0, 1, 7, 8, 9, 40, 300, 0x7FF];
            for pulse in [&mut apu.pulse1, &mut apu.pulse2] {
                pulse.period = periods[random(8) as usize];
                pulse.timer = random(pulse.period as u32 + 1) as i32;
                pulse.duty = random(4) as usize;
                pulse.step = random(8) as usize;
                pulse.length.value = [0, 1, 20][random(3) as usize];
                pulse.envelope.set(random(256) as u8);
                pulse.sweep_shift = random(8) as u8;
                pulse.sweep_negate = random(2) != 0;
                pulse.update_target();
            }
            apu.triangle.period = periods[random(8) as usize];
            apu.triangle.timer = random(apu.triangle.period as u32 + 1) as i32;
            apu.triangle.linear = [0, 5][random(2) as usize];
            apu.triangle.length.value = [0, 9][random(2) as usize];
            apu.noise.write(2, random(256) as u8);
            apu.noise.timer = random(apu.noise.period as u32 + 1) as i32;
            apu.noise.envelope.set(random(256) as u8);
            apu.noise.length.value = [0, 1, 20][random(3) as usize];
            apu.noise.shift = random(0x7FFF) as u16 + 1;
            apu.dmc.output = random(128) as u8;
            apu.dmc.silence = random(2) != 0;
            apu.dmc.shift = random(256) as u8;
            apu.dmc.buffer = (random(2) != 0).then_some(random(256) as u8);
            apu.dmc.bits = 1 + random(8) as u8;
            apu.dmc.timer = random(100) as i32;
            apu.dmc.remaining = [0, 50][random(2) as usize];
            apu.expansion = [0.0, 0.125][random(2) as usize];
            apu.level_dirty = true;
            for _ in 0..40 {
                apu.clock();
            }
            apu
        };
        let mut seen = [0u32; 2];
        for case in 1..=3_000u32 {
            let seed = case.wrapping_mul(0x9E37_79B9);
            let (mut apu, mut each) = (channels(seed), channels(seed));
            let mut x = !seed;
            let mut random = |limit: u32| below(&mut x, limit);
            let state = |apu: &Apu| bincode::serialize(apu).unwrap();
            assert!(state(&apu) == state(&each));
            let mut left = apu.quiet_clocks();
            while left > 0 {
                let most = [4, 70, 2_000][random(3) as usize];
                let n = (1 + random(most)).min(left);
                left -= n;
                apu.run_quiet(n);
                for _ in 0..n {
                    each.clock();
                }
                assert!(state(&apu) == state(&each), "case {case}, {n} clocks");
                seen[0] += 1;
                if random(6) == 0 {
                    break;
                }
            }
            let bits = |apu: &Apu| apu.samples.iter().map(|s| s.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&apu), bits(&each), "case {case}");
            seen[1] += apu.samples.len() as u32;
        }
        assert!(seen[0] > 3_000 && seen[1] > 100_000, "{seen:?}");
    }

    /// (Turbo.) Outputs computed ahead in pieces, as samples arrive, are the
    /// ones `take_samples` computes alone, bit for bit, and leave the same history.
    #[test]
    fn filter_ahead_is_take_samples() {
        let new = || Apu::new(true, 44_100, ApuTables::Ntsc, false, false);
        let (mut plain, mut ahead) = (new(), new());
        let mut x = 0x1234_5678u32;
        for take in 0..6 {
            for _ in 0..(2_000 + take * 37) {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let sample = (x >> 8) as f64 / (1u32 << 24) as f64 - 0.5;
                plain.samples.push(sample);
                ahead.samples.push(sample);
                if x % 7 == 0 {
                    ahead.filter_ahead(3);
                }
            }
            let a: Vec<u64> = plain.take_samples().iter().map(|v| v.to_bits()).collect();
            let b: Vec<u64> = ahead.take_samples().iter().map(|v| v.to_bits()).collect();
            assert_eq!(a, b);
            assert_eq!(plain.history, ahead.history);
            assert_eq!(plain.samples, ahead.samples);
        }
    }

    /// The table is what `lowpass_taps` computes where the libm agrees with
    /// the reference's (glibc; Windows' too). Where it does not, this fails,
    /// and the table is why the board's audio still matches there.
    #[test]
    fn taps_44100_table_is_the_computed_taps() {
        let computed: Vec<u64> = lowpass_taps(19_845.0, 176_400.0, TAPS)
            .iter()
            .map(|t| t.to_bits())
            .collect();
        assert_eq!(computed, TAPS_44100.to_vec());
    }
}
