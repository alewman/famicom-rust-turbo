// SPDX-License-Identifier: MIT
//! Turbo's save states against famicom-rust-fast's (docs/observable-contract.md,
//! "Save states"). For each ROM, both boards run from power with the same input to
//! the same instruction boundary (frame `--at`, then a ROM-dependent number of
//! cycles, as famicom-state-roundtrip spreads it), and then:
//!
//! 1. **equal**: turbo's state (`save_snapshot`, the body without header or
//!    compression) is the oracle's, byte for byte;
//! 2. **oracle into turbo**: the oracle's `save_state`, loaded into a fresh turbo
//!    console, continues to frame `--to` observably as the oracle's own run does;
//! 3. **turbo into oracle**: the same the other way.
//!
//! "Observably" is the contract's: every CPU-bus cycle, the picture, the audio, the
//! CPU's registers and the clock, per frame; the PPU's internal v, t and status are
//! left out.
//!
//!     state-equal ROM... [--machine KEY|auto] [--at A] [--to B] [--input FILE] [--seed S]
//!
//! `--input`: lines `FRAME PAD BUTTONS` (hex) applied to a standard pad before that
//! frame (scripts/inputs/start-mash.txt by default).

use std::collections::HashMap;
use std::path::Path;

type Inputs = HashMap<u64, Vec<(usize, u8)>>;

/// The two boards' code, written once: the same functions over `turbo` and
/// `oracle`, which have the same API.
macro_rules! board_functions {
    ($module:ident, $krate:ident) => {
        mod $module {
            use super::Inputs;
            use $krate::joypad::StandardController;
            use $krate::{Machine, System};

            pub use $krate::state::{load_state, save_snapshot, save_state};

            pub fn machine(data: &[u8], key: &str) -> Result<Machine, String> {
                if key == "auto" {
                    System::machine_for(data)
                } else {
                    Machine::by_key(key).ok_or_else(|| format!("no machine {key}"))
                }
            }

            pub fn fresh(data: &[u8], key: &str) -> Result<System, String> {
                let mut system = System::from_rom(data, machine(data, key)?, None)?;
                system.board().bus_log = Some(Vec::new());
                Ok(system)
            }

            /// One frame's observables as a digest (contract: not the PPU's v, t
            /// or status).
            fn digest(system: &mut System) -> u64 {
                let mut hasher = crc32fast::Hasher::new();
                let samples = system.take_samples();
                let board = &system.cpu.bus;
                for packed in board.bus_log.as_ref().unwrap() {
                    hasher.update(&packed.to_le_bytes());
                }
                for value in &board.ppu.picture {
                    hasher.update(&value.to_le_bytes());
                }
                for sample in &samples {
                    hasher.update(&sample.to_le_bytes());
                }
                let cpu = &system.cpu;
                hasher.update(&[cpu.a, cpu.x, cpu.y, cpu.s, cpu.p]);
                hasher.update(&cpu.pc.to_le_bytes());
                hasher.update(&board.t.to_le_bytes());
                ((samples.len() as u64) << 32) | hasher.finalize() as u64
            }

            pub fn run(
                system: &mut System,
                frames: std::ops::Range<u64>,
                inputs: &Inputs,
            ) -> Vec<u64> {
                let mut out = Vec::new();
                for frame in frames {
                    for &(pad, buttons) in inputs.get(&frame).into_iter().flatten() {
                        if let Some(pad) = system.board().pads[pad]
                            .as_any_mut()
                            .downcast_mut::<StandardController>()
                        {
                            pad.buttons = buttons;
                        }
                    }
                    system.board().bus_log.as_mut().unwrap().clear();
                    system.run_frames(1);
                    out.push(digest(system));
                }
                out
            }

            /// Power, `at` frames, then `extra` cycles (to an instruction boundary).
            pub fn to_point(
                data: &[u8],
                key: &str,
                at: u64,
                extra: i64,
                inputs: &Inputs,
            ) -> Result<System, String> {
                let mut system = fresh(data, key)?;
                run(&mut system, 0..at, inputs);
                system.run_cycles(extra);
                Ok(system)
            }
        }
    };
}

board_functions!(t, turbo);
board_functions!(o, oracle);

/// famicom-state-roundtrip's spread: a ROM-dependent cycle count, so the states
/// are taken mid-frame at different places.
fn spread(seed: u64, rom: &str) -> i64 {
    let mut x = seed
        ^ rom.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100_0000_01B3)
        });
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x % 20_000) as i64
}

fn first_difference(a: &[u64], b: &[u64], from: u64) -> Option<u64> {
    if let Some(i) = a.iter().zip(b).position(|(x, y)| x != y) {
        return Some(from + i as u64);
    }
    (a.len() != b.len()).then(|| from + a.len().min(b.len()) as u64)
}

fn check(
    rom: &str,
    key: &str,
    at: u64,
    to: u64,
    inputs: &Inputs,
    seed: u64,
) -> Result<String, String> {
    let data = turbo::cartridge::read_rom_file(Path::new(rom), turbo::cartridge::ROM_SUFFIXES)?;
    let extra = spread(seed, rom);

    // 1. Equal states at the same boundary.
    let ours = t::to_point(&data, key, at, extra, inputs)?;
    let theirs = o::to_point(&data, key, at, extra, inputs)?;
    let (a, b) = (t::save_snapshot(&ours), o::save_snapshot(&theirs));
    if a != b {
        let at_byte = a
            .iter()
            .zip(&b)
            .position(|(x, y)| x != y)
            .unwrap_or(a.len().min(b.len()));
        return Ok(format!(
            "states differ: {} and {} bytes, first at byte {at_byte} (turbo, oracle)",
            a.len(),
            b.len()
        ));
    }

    // The oracle's uninterrupted run from that boundary is the expected.
    let mut theirs = theirs;
    let state = o::save_state(&theirs);
    let expected = o::run(&mut theirs, at + 1..to, inputs);

    // 2. The oracle's state in a fresh turbo.
    let mut into_turbo = t::fresh(&data, key)?;
    t::load_state(&mut into_turbo, &state)?;
    let got = t::run(&mut into_turbo, at + 1..to, inputs);
    if let Some(frame) = first_difference(&expected, &got, at + 1) {
        return Ok(format!(
            "the oracle's state in turbo differs at frame {frame}"
        ));
    }

    // 3. Turbo's state in a fresh oracle.
    let ours = ours;
    let state = t::save_state(&ours);
    let mut into_oracle = o::fresh(&data, key)?;
    o::load_state(&mut into_oracle, &state)?;
    let got = o::run(&mut into_oracle, at + 1..to, inputs);
    if let Some(frame) = first_difference(&expected, &got, at + 1) {
        return Ok(format!(
            "turbo's state in the oracle differs at frame {frame}"
        ));
    }

    Ok(format!(
        "equal ({} bytes at frame {at} + {extra} cycles), and each loads into the other: \
         frames {}..{to} observably identical",
        a.len(),
        at + 1
    ))
}

fn main() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut args = std::env::args().skip(1);
    let (mut roms, mut key, mut at, mut to, mut seed) =
        (Vec::new(), "auto".to_string(), 120u64, 240u64, 1u64);
    let mut input = format!("{root}/scripts/inputs/start-mash.txt");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--machine" => key = args.next().unwrap(),
            "--at" => at = args.next().unwrap().parse().unwrap(),
            "--to" => to = args.next().unwrap().parse().unwrap(),
            "--input" => input = args.next().unwrap(),
            "--seed" => seed = args.next().unwrap().parse().unwrap(),
            _ => roms.push(arg),
        }
    }
    let mut inputs: Inputs = HashMap::new();
    for line in std::fs::read_to_string(&input)
        .unwrap_or_else(|e| panic!("{input}: {e}"))
        .lines()
    {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() == 3 && !line.starts_with('#') {
            if let (Ok(frame), Ok(pad), Ok(buttons)) = (
                parts[0].parse::<u64>(),
                parts[1].parse::<usize>(),
                u8::from_str_radix(parts[2], 16),
            ) {
                inputs.entry(frame).or_default().push((pad, buttons));
            }
        }
    }
    let mut failed = 0;
    for rom in &roms {
        let verdict =
            check(rom, &key, at, to, &inputs, seed).unwrap_or_else(|e| format!("error: {e}"));
        if !verdict.starts_with("equal") {
            failed += 1;
        }
        println!("{rom}: {verdict}");
    }
    println!(
        "{} of {} equal and interchangeable",
        roms.len() - failed,
        roms.len()
    );
    std::process::exit(i32::from(failed > 0));
}
