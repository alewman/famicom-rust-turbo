// SPDX-License-Identifier: MIT
//! Turbo's bulk paths (loops that wait, plain cycles, $2007 writes with nothing drawn)
//! and boards run late, against the same program one instruction at a time and every cycle
//! as inherited, which takes none of them: the whole state after each frame, byte for byte.
//! The programs are ours, a few bytes each: loops that read what no game in the case tables waits on.

use famicom_rust::{
    peripherals::{
        grey_palette, ExpansionPads, FamicomZapper, HoriAdapter, TapPort, Vaus, VausFamicom, Zapper,
    },
    state::save_state,
    System,
};

/// An NROM image (32 KB, CHR RAM): `reset` at $8000, `nmi` at $9000, `irq` at $9100.
fn rom(reset: &[u8], nmi: &[u8], irq: &[u8]) -> Vec<u8> {
    let mut prg = vec![0xEAu8; 0x8000];
    prg[..reset.len()].copy_from_slice(reset);
    prg[0x1000..0x1000 + nmi.len()].copy_from_slice(nmi);
    prg[0x1100..0x1100 + irq.len()].copy_from_slice(irq);
    prg[0x7FFA..].copy_from_slice(&[0x00, 0x90, 0x00, 0x80, 0x00, 0x91]);
    let mut rom = vec![b'N', b'E', b'S', 0x1A, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    rom.extend(prg);
    rom
}

/// An image of `mapper`'s (32 KB, CHR RAM): `main` at $E000, `irq` at $F000, an NMI that
/// only returns; all in the last 8 KB, which these boards have there from power on.
fn board(mapper: u8, main: &[u8], irq: &[u8]) -> Vec<u8> {
    let mut prg = vec![0xEAu8; 0x8000];
    prg[0x6000..0x6000 + main.len()].copy_from_slice(main);
    prg[0x7000..0x7000 + irq.len()].copy_from_slice(irq);
    prg[0x7100] = RTI;
    prg[0x7FFA..].copy_from_slice(&[0x00, 0xF1, 0x00, 0xE0, 0x00, 0xF0]);
    let mut rom = vec![b'N', b'E', b'S', 0x1A, 2, 0, mapper << 4, mapper & 0xF0];
    rom.resize(16, 0);
    rom.extend(prg);
    rom
}

/// `cycles` (not 1) of nothing: NOPs, and LDA $00 for an odd one.
fn delay(cycles: usize) -> Vec<u8> {
    let mut p = if cycles & 1 != 0 {
        vec![0xA5, 0x00]
    } else {
        vec![]
    };
    p.resize(p.len() + (cycles - 3 * (cycles & 1)) / 2, 0xEA);
    p
}

fn same_frame_by_frame(name: &str, rom: &[u8], frames: u32) {
    same_with(name, rom, frames, |_| {});
}

/// The same in mid-frame: after `frames`, `stops` runs of 997 cycles, a state at the end of
/// each (they end at another dot of another line every time).
fn same_at_odd_stops(name: &str, rom: &[u8], frames: u32, stops: u32) {
    let machine = || System::machine_for(rom).unwrap();
    let mut bulk = System::from_rom(rom, machine(), None).unwrap();
    let mut single = System::from_rom(rom, machine(), None).unwrap();
    single.cpu.bus.every_cycle = true;
    bulk.run_frames(frames as u64);
    for stop in 0..=stops {
        while single.cycles() < bulk.cycles() {
            single.step();
        }
        assert!(
            save_state(&bulk) == save_state(&single),
            "{name}: the state differs at stop {stop}"
        );
        bulk.run_cycles(997);
    }
}

/// The same with something plugged in.
fn same_with(name: &str, rom: &[u8], frames: u32, plug: impl Fn(&mut System)) {
    let new = || {
        let mut machine = System::machine_for(rom).unwrap();
        machine.famicom_audio_through_cart = true;
        System::from_rom(rom, machine, None).unwrap()
    };
    let (mut bulk, mut single) = (new(), new());
    plug(&mut bulk);
    plug(&mut single);
    single.cpu.bus.every_cycle = true;
    for frame in 1..=frames {
        bulk.run_frames(1);
        while single.cpu.bus.ppu.frame < bulk.cpu.bus.ppu.frame {
            single.step();
        }
        assert_eq!(
            bulk.instructions, single.instructions,
            "{name}, frame {frame}"
        );
        // (The samples since the frame before: a state holds only the one under way.)
        assert!(
            bulk.take_samples() == single.take_samples(),
            "{name}: the sound differs in frame {frame}"
        );
        assert!(
            save_state(&bulk) == save_state(&single),
            "{name}: the state differs after frame {frame}"
        );
    }
}

const RTI: u8 = 0x40;
/// SEI; CLD; LDX #$FF; TXS; then two waits for vblank.
#[rustfmt::skip] // bytes by instruction
const START: [u8; 15] = [
    0x78, 0xD8, 0xA2, 0xFF, 0x9A, 0x2C, 0x02, 0x20, 0x10, 0xFB, 0x2C, 0x02, 0x20, 0x10, 0xFB,
];

fn after_start(rest: &[u8]) -> Vec<u8> {
    START.iter().chain(rest).copied().collect()
}

#[test]
fn a_loop_that_reads_vram() {
    // loop: LDA $2007; LDA #0; JMP loop. Every round steps the address: not one to skip.
    let program = after_start(&[0xAD, 0x07, 0x20, 0xA9, 0x00, 0x4C, 0x0F, 0x80]);
    same_frame_by_frame("LDA $2007", &rom(&program, &[RTI], &[RTI]), 12);
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn a_loop_that_reads_the_controller() {
    // LDA #1, STA $4016, LDA #0, STA $4016; loop: LDA $4016; LDA #0; JMP loop. The port shifts.
    let program = after_start(&[
        0xA9, 0x01, 0x8D, 0x16, 0x40, 0xA9, 0x00, 0x8D, 0x16, 0x40, 0xAD, 0x16, 0x40, 0xA9, 0x00, 0x4C, 0x19, 0x80,
    ]);
    same_frame_by_frame("LDA $4016", &rom(&program, &[RTI], &[RTI]), 12);
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn a_loop_that_reads_the_sound_status() {
    // The frame IRQ on ($4017 = 0) and masked; loop: LDA $4015; AND #$40; BEQ loop; then INC $00
    // and round again. Reading clears the flag it waits for.
    let program = after_start(&[
        0xA9, 0x00, 0x8D, 0x17, 0x40, 0xAD, 0x15, 0x40, 0x29, 0x40, 0xF0, 0xF9, 0xE6, 0x00, 0x4C, 0x14, 0x80,
    ]);
    same_frame_by_frame("LDA $4015", &rom(&program, &[RTI], &[RTI]), 12);
}

/// $3F00 up: the palette; sprite 0 at `y`, a solid tile, and `more` sprites on one line;
/// a solid background; rendering on. Then the loop given, at a page's start.
#[rustfmt::skip] // bytes by instruction
fn picture(y: u8, more: u8, wait: &[u8]) -> Vec<u8> {
    let mut p = after_start(&[
        // $2006 = $0000: tiles 0 and 1 solid (32 bytes of $FF).
        0xA9, 0x00, 0x8D, 0x06, 0x20, 0x8D, 0x06, 0x20, 0xA2, 0x20, 0xA9, 0xFF, 0x8D, 0x07, 0x20, 0xCA, 0xD0, 0xFA,
        // $2006 = $3F00: 32 colours.
        0xA9, 0x3F, 0x8D, 0x06, 0x20, 0xA9, 0x00, 0x8D, 0x06, 0x20, 0xA2, 0x20, 0x8E, 0x07, 0x20, 0xCA, 0xD0, 0xFA,
        // $0200-$02FF: every sprite off the screen.
        0xA9, 0xF8, 0xA2, 0x00, 0x9D, 0x00, 0x02, 0xE8, 0xD0, 0xFA,
        // Sprite 0.
        0xA9, y, 0x8D, 0x00, 0x02, 0xA9, 0x00, 0x8D, 0x01, 0x02, 0x8D, 0x02, 0x02, 0xA9, 0x40, 0x8D, 0x03, 0x02,
    ]);
    for n in 1..=more {
        p.extend([0xA9, 100, 0x8D, n * 4, 0x02]);
    }
    if more == 8 {
        // Behind the eighth the search steps through the sprites' bytes: the tenth's tile
        // is taken for a Y in range, and the flag set with 8 sprites on the line.
        p.extend([0xA9, 100, 0x8D, 41, 0x02]);
    }
    p.extend([
        // OAM DMA, scroll 0, NMI off, both layers on.
        0xA9, 0x00, 0x8D, 0x03, 0x20, 0xA9, 0x02, 0x8D, 0x14, 0x40, 0xA9, 0x00, 0x8D, 0x05, 0x20, 0x8D, 0x05, 0x20,
        0x8D, 0x00, 0x20, 0xA9, 0x1E, 0x8D, 0x01, 0x20,
    ]);
    p.resize(0x100, 0xEA);
    p.extend(wait);
    p
}

/// loop: LDA $2002; NOP; AND #mask; BEQ loop; INC $10; LDA $2002; AND #mask; BNE -7;
/// JMP $8100. The first loop is the longer, so that when it ends shows in what follows.
#[rustfmt::skip] // bytes by instruction
fn wait_for(mask: u8) -> [u8; 20] {
    [
        0xAD, 0x02, 0x20, 0xEA, 0x29, mask, 0xF0, 0xF8, 0xE6, 0x10, 0xAD, 0x02, 0x20, 0x29, mask, 0xD0, 0xF9, 0x4C, 0x00,
        0x81,
    ]
}

#[test]
fn a_loop_that_waits_for_sprite_0() {
    for y in [0, 1, 7, 30, 64, 100, 198, 230, 238, 239, 240] {
        let program = picture(y, 0, &wait_for(0x40));
        same_frame_by_frame(
            &format!("sprite 0 at {y}"),
            &rom(&program, &[RTI], &[RTI]),
            12,
        );
    }
}

#[test]
fn a_loop_that_waits_for_overflow() {
    // 7, 8, 9 sprites on a line, then 20: the ninth sets the flag, or the diagonal search
    // finds something behind the eighth.
    for more in [6, 7, 8, 9, 20] {
        let program = picture(200, more, &wait_for(0x20));
        same_frame_by_frame(
            &format!("{more} sprites"),
            &rom(&program, &[RTI], &[RTI]),
            12,
        );
    }
}

#[test]
fn a_loop_that_waits_for_vblank_with_sprites_on() {
    let program = picture(64, 12, &wait_for(0x80));
    same_frame_by_frame("vblank", &rom(&program, &[RTI], &[RTI]), 12);
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn a_loop_that_counts_in_memory_beside_an_nmi() {
    // NMI on; loop: INC $20; LDA $21; JMP loop; the NMI: INC $21; writes 300 bytes of
    // $2007 with rendering off, INC $2007 (two writes in a row), and into the palette.
    let main = after_start(&[0xA9, 0x80, 0x8D, 0x00, 0x20, 0xE6, 0x20, 0xA5, 0x21, 0x4C, 0x14, 0x80]);
    let nmi = [
        0xE6, 0x21, 0xA9, 0x3E, 0x8D, 0x06, 0x20, 0xA9, 0x90, 0x8D, 0x06, 0x20, 0xA2, 0x00, 0x8E, 0x07, 0x20, 0xCA, 0xD0,
        0xFA, 0xEE, 0x07, 0x20, 0xAD, 0x02, 0x20, RTI,
    ];
    same_frame_by_frame("$2007 writes", &rom(&main, &nmi, &[RTI]), 20);
}

#[test]
fn writes_to_vram_across_frames() {
    // Nothing drawn; loop: STX $2007; DEX; JMP loop, and one with two more NOPs: in some
    // frame the write is the instruction the frame ends in.
    for nops in 0..4 {
        let mut rest = vec![0x8E, 0x07, 0x20, 0xCA];
        rest.extend(vec![0xEA; nops]);
        rest.extend([0x4C, 0x0F, 0x80]);
        same_frame_by_frame("STX $2007", &rom(&after_start(&rest), &[RTI], &[RTI]), 90);
    }
}

#[test]
fn a_loop_that_writes_a_register_the_same_each_round() {
    // Nothing drawn; loop: STX $2007; JMP loop. No register of the CPU's ever changes: only
    // the write itself tells such a round from one that waits.
    for nops in 0..3 {
        let mut rest = vec![0x8E, 0x07, 0x20];
        rest.extend(vec![0xEA; nops]);
        rest.extend([0x4C, 0x0F, 0x80]);
        same_frame_by_frame(
            "STX $2007 alone",
            &rom(&after_start(&rest), &[RTI], &[RTI]),
            20,
        );
    }
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn a_loop_beside_the_frame_irq() {
    // $4017 = 0, CLI; loop: LDA $30; BEQ loop; LDA #0; STA $30; JMP loop. The IRQ: INC $30;
    // LDA $4015; RTI. A masked IRQ also stands while the loop's store runs.
    let main = after_start(&[
        0xA9, 0x00, 0x8D, 0x17, 0x40, 0x58, 0xA5, 0x30, 0xF0, 0xFC, 0xA9, 0x00, 0x85, 0x30, 0x4C, 0x15, 0x80,
    ]);
    let irq = [0x48, 0xE6, 0x30, 0xAD, 0x15, 0x40, 0x68, RTI];
    same_frame_by_frame("the frame IRQ", &rom(&main, &[RTI], &irq), 12);
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn a_status_loop_left_by_the_frame_irq() {
    // Nothing drawn; loop: 10 x LDA ($60,X); BIT $2002; JMP loop. The IRQ: JMP to itself. The
    // latch's upper bits were last driven by the last read before it, wherever that falls.
    for wait in 1..=16 {
        let mut main = after_start(&[
            0xA9, 0x40, 0x8D, 0x17, 0x40, 0xA0, 0x04, 0xA2, wait, 0xCA, 0xD0, 0xFD, 0x88, 0xD0, 0xFA,
            0xA9, 0x00, 0x8D, 0x17, 0x40, 0x58, 0xA2, 0x00,
        ]);
        assert_eq!(main.len(), 0x26);
        main.extend([0xA1, 0x60].repeat(10));
        main.extend([0x2C, 0x02, 0x20, 0x4C, 0x26, 0x80]);
        same_frame_by_frame("BIT $2002 and the frame IRQ", &rom(&main, &[RTI], &[0x4C, 0x00, 0x91]), 6);
    }
}

#[test]
fn mmc5_counts_no_write_as_a_read() {
    // Nothing drawn, $2007 from $0000 up; loop: STX $2007; JMP loop.
    let main = after_start(&[0x8E, 0x07, 0x20, 0x4C, 0x0F, 0xE0]);
    same_frame_by_frame("MMC5, STX $2007", &board(5, &main, &[RTI]), 6);
}

/// The MMC5's ROM in all of $8000-$FFFF; rendering on in vblank, and `cycles` more than some 6,400 later, in the picture, `then`.
#[rustfmt::skip] // bytes by instruction
fn in_the_picture(cycles: usize, then: &[u8]) -> Vec<u8> {
    let mut main = after_start(&[
        0xA9, 0x80, 0x8D, 0x14, 0x51, 0x8D, 0x15, 0x51, 0x8D, 0x16, 0x51,
        0xA9, 0x1E, 0x8D, 0x01, 0x20, 0xA0, 0x05, 0xA2, 0x00, 0xCA, 0xD0, 0xFD, 0x88, 0xD0, 0xFA,
    ]);
    main.extend(delay(cycles));
    main.extend(then);
    let here = 0xE000 + main.len() as u16;
    main.extend([0x4C, here as u8, (here >> 8) as u8]);
    main
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn mmc5_leaves_the_frame_when_the_picture_goes_off() {
    // LDA #0; STA $2001; four times LDA $5204, kept.
    let then = [
        0xA9, 0x00, 0x8D, 0x01, 0x20, 0xAD, 0x04, 0x52, 0x85, 0x40, 0xAD, 0x04, 0x52, 0x85, 0x41,
        0xAD, 0x04, 0x52, 0x85, 0x42, 0xAD, 0x04, 0x52, 0x85, 0x43,
    ];
    for cycles in 2..22 {
        same_frame_by_frame("MMC5, $2001 = 0", &board(5, &in_the_picture(cycles, &then), &[RTI]), 5);
    }
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn mmc5_leaves_the_frame_when_the_vector_is_read() {
    // LDA $FFFA; LDA $5204, kept.
    let then = [0xAD, 0xFA, 0xFF, 0xAD, 0x04, 0x52, 0x85, 0x40];
    for cycles in 2..22 {
        same_frame_by_frame("MMC5, LDA $FFFA", &board(5, &in_the_picture(cycles, &then), &[RTI]), 5);
    }
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn a_sound_chip_that_is_heard() {
    // The VRC6's first pulse: duty and volume, a period, on; then JMP to itself.
    let main = after_start(&[
        0xA9, 0x7F, 0x8D, 0x00, 0x90, 0xA9, 0x53, 0x8D, 0x01, 0x90, 0xA9, 0x80, 0x8D, 0x02, 0x90, 0x4C, 0x1E, 0xE0,
    ]);
    same_frame_by_frame("the VRC6 heard", &board(24, &main, &[RTI]), 6);
}

/// LDA #value; STA address for each.
fn pokes(list: &[(u16, u8)]) -> Vec<u8> {
    list.iter()
        .flat_map(|&(address, value)| {
            let [low, high] = address.to_le_bytes();
            [0xA9, value, 0x8D, low, high]
        })
        .collect()
}

/// A sound chip set up by `first`, then for ever `on`, a wait, `off`, a wait: heard, changed
/// at many places of a frame, and silent again if `off` makes it so. IRQs are let in; the
/// VRC6's own is acknowledged, counted in $30, and $4017 written, after which the APU has
/// clocks that are not quiet, run one by one.
#[rustfmt::skip] // bytes by instruction
fn sounding(name: &str, mapper: u8, first: &[(u16, u8)], on: &[(u16, u8)], off: &[(u16, u8)]) {
    for cycles in [2, 3, 4, 5, 60, 61, 62] {
        let mut main = after_start(&pokes(first));
        main.extend(pokes(&[(0x4017, 0x40)]));
        main.push(0x58); // CLI
        let again = 0xE000 + main.len() as u16;
        for list in [on, off] {
            main.extend(pokes(list));
            main.extend([0xA0, 0x03, 0xA2, 0x00, 0xCA, 0xD0, 0xFD, 0x88, 0xD0, 0xFA]);
            main.extend(delay(cycles));
        }
        main.extend([0x4C, again as u8, (again >> 8) as u8]);
        let mut irq = vec![0x48];
        irq.extend(pokes(&[(0xF002, 0x00), (0x4017, 0x40)]));
        irq.extend([0xE6, 0x30, 0x68, RTI]);
        same_frame_by_frame(name, &board(mapper, &main, &irq), 6);
    }
}

#[test]
fn the_vrc6_on_and_off() {
    // A pulse and the sawtooth.
    let first = [(0x9001, 0x53), (0xB000, 0x07), (0xB001, 0x31)];
    let on = [(0x9000, 0x3F), (0x9002, 0x80), (0xB002, 0x80)];
    let off = [(0x9002, 0x00), (0xB002, 0x00)];
    sounding("the VRC6 on and off", 24, &first, &on, &off);
}

#[test]
fn the_vrc6_with_its_irq() {
    // The same pulse, a sawtooth that moves every 34 cycles, and an IRQ every 256.
    let first = [
        (0x9001, 0x53),
        (0x9000, 0x3F),
        (0xB000, 0x07),
        (0xB001, 0x10),
        (0xB002, 0x80),
        (0xF000, 0x00),
        (0xF001, 0x07),
    ];
    sounding(
        "the VRC6 and its IRQ",
        24,
        &first,
        &[(0x9002, 0x80)],
        &[(0x9002, 0x81)],
    );
    // And by its scanlines, every 9th of 341 thirds of a cycle.
    let first = [
        (0x9001, 0x53),
        (0x9000, 0x3F),
        (0xF000, 0xF7),
        (0xF001, 0x03),
    ];
    let (on, off) = ([(0x9002, 0x80)], [(0x9002, 0x81)]);
    sounding("the VRC6 and its lines", 24, &first, &on, &off);
}

#[test]
fn the_vrc7_on_and_off() {
    // Channel 0: instrument 3 at full volume, a note, key on; key off.
    let first = [
        (0x9010, 0x30),
        (0x9030, 0x30),
        (0x9010, 0x10),
        (0x9030, 0x80),
        (0x9010, 0x20),
    ];
    sounding(
        "the VRC7 on and off",
        85,
        &first,
        &[(0x9030, 0x17)],
        &[(0x9030, 0x07)],
    );
}

#[test]
fn the_5b_on_and_off() {
    // Channel A's tone; its volume 15, then 0.
    let first = [
        (0xC000, 0),
        (0xE000, 0x09),
        (0xC000, 7),
        (0xE000, 0x3E),
        (0xC000, 8),
    ];
    sounding(
        "the 5B on and off",
        69,
        &first,
        &[(0xE000, 0x0F)],
        &[(0xE000, 0x00)],
    );
}

#[test]
fn the_mmc5_on_and_off() {
    // Its first pulse, and its PCM level; the pulse off by $5015.
    let first = [(0x5000, 0xBF), (0x5002, 0x31)];
    let on = [(0x5015, 0x01), (0x5003, 0x08), (0x5011, 0x40)];
    sounding(
        "the MMC5 on and off",
        5,
        &first,
        &on,
        &[(0x5015, 0x00), (0x5011, 0x10)],
    );
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn sunsoft_4_with_its_nametables_in_chr() {
    // $0000 to $27FF full of X ^ Y; then CHR banks of 2 KB, two nametable banks of 1 KB, and
    // each mirroring, the nametables in CHR and (without bit 4) in CIRAM.
    for mode in [0x10, 0x11, 0x12, 0x13, 0x00] {
        for (control, x, y) in [(0x00, 0, 0), (0x10, 131, 100), (0x22, 5, 60)] {
            let mut main = after_start(&pokes(&[
                (0x8000, 0), (0x9000, 1), (0xA000, 2), (0xB000, 3), (0x2006, 0x00), (0x2006, 0x00),
            ]));
            main.extend([
                0xA0, 0x28, 0xA2, 0x00, 0x84, 0x10,
                0x8A, 0x45, 0x10, 0x8D, 0x07, 0x20, 0xE8, 0xD0, 0xF7, 0x88, 0xD0, 0xF2,
            ]);
            main.extend(pokes(&[(0x2006, 0x3F), (0x2006, 0x00)]));
            main.extend([0xA2, 0x1F, 0x8A, 0x8D, 0x07, 0x20, 0xCA, 0x10, 0xF9]);
            main.extend(pokes(&[
                (0xC000, 0x03), (0xD000, 0x06), (0xE000, mode), (0xA000, 0),
                (0x2006, 0x00), (0x2006, 0x00), (0x2000, control), (0x2005, x), (0x2005, y), (0x2001, 0x1E),
            ]));
            let here = 0xE000 + main.len() as u16;
            main.extend([0x4C, here as u8, (here >> 8) as u8]);
            same_frame_by_frame(&format!("Sunsoft-4, $E000 = {mode:02X}"), &board(68, &main, &[RTI]), 13);
        }
    }
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn mmc5_with_every_kind_of_nametable() {
    // Patterns, both CIRAM pages, the extended RAM and the fill all full of different
    // bytes; then a layout of $5105 and a scroll that comes past all four quarters,
    // with the extended RAM a nametable (mode 0) and the tiles' attributes (mode 1).
    for layout in [0xE4, 0x44, 0x50, 0x55, 0x1B, 0x14, 0xD8, 0x4E, 0x72] {
        for (control, x, y, mode) in [
            (0x00, 0, 0, 0), (0x20, 131, 100, 0), (0x02, 5, 60, 0),
            (0x00, 0, 0, 1), (0x20, 131, 100, 1), (0x12, 5, 60, 1),
        ] {
            let mut main = after_start(&pokes(&[(0x5105, 0x44), (0x2006, 0x00), (0x2006, 0x00)]));
            // 40 pages of X ^ Y to $2007: $0000 to $27FF.
            main.extend([
                0xA0, 0x28, 0xA2, 0x00, 0x84, 0x10,
                0x8A, 0x45, 0x10, 0x8D, 0x07, 0x20, 0xE8, 0xD0, 0xF7, 0x88, 0xD0, 0xF2,
            ]);
            main.extend(pokes(&[(0x2006, 0x3F), (0x2006, 0x00)]));
            main.extend([0xA2, 0x1F, 0x8A, 0x8D, 0x07, 0x20, 0xCA, 0x10, 0xF9]);
            main.extend(pokes(&[(0x5104, 0x02)]));
            main.extend([
                0xA2, 0x00, 0x8A, 0x9D, 0x00, 0x5C, 0x9D, 0x00, 0x5D, 0x9D, 0x00, 0x5E, 0x9D, 0x00, 0x5F,
                0xE8, 0xD0, 0xF0,
            ]);
            main.extend(pokes(&[
                (0x5104, mode), (0x5130, 0x01), (0x5101, 0x03),
                (0x5120, 0), (0x5121, 1), (0x5122, 2), (0x5123, 3), (0x5124, 4), (0x5125, 5), (0x5126, 6), (0x5127, 7),
                (0x5128, 5), (0x5129, 3), (0x512A, 6), (0x512B, 0), (0x5106, 0x55), (0x5107, 0x02), (0x5105, layout),
                (0x2006, 0x00), (0x2006, 0x00), (0x2000, control), (0x2005, x), (0x2005, y), (0x2001, 0x1E),
            ]));
            let here = 0xE000 + main.len() as u16;
            main.extend([0x4C, here as u8, (here >> 8) as u8]);
            let name = format!("MMC5, $5105 = {layout:02X}, $5104 = {mode}");
            let rom = board(5, &main, &[RTI]);
            same_frame_by_frame(&name, &rom, 13);
            if layout == 0xE4 {
                same_at_odd_stops(&name, &rom, 12, 90);
            }
        }
    }
}

/// Each frame, with the sprites at $0000: the background at `before`, rendering on, the
/// MMC3's IRQ at the `latch` + 1st rise of A12 that counts; `cycles` more than some 6,400
/// later STA $2000; STX $2000 (12 dots apart, `a` and `x`); and as long after that the
/// background at $1000. The IRQ counts in $30 and turns the emphasis on.
#[rustfmt::skip] // bytes by instruction
fn mmc3_there_and_back(before: u8, latch: u8, cycles: usize, a: u8, x: u8) -> Vec<u8> {
    let mut main = after_start(&[
        0xA9, 0x40, 0x8D, 0x17, 0x40, 0x58,
        0x2C, 0x02, 0x20, 0x10, 0xFB, 0xA9, before, 0x8D, 0x00, 0x20, 0xA9, 0x1E, 0x8D, 0x01, 0x20,
        0xA9, latch, 0x8D, 0x00, 0xC0, 0x8D, 0x01, 0xC0, 0x8D, 0x01, 0xE0,
    ]);
    let wait = [0xA0, 0x05, 0xA2, 0x00, 0xCA, 0xD0, 0xFD, 0x88, 0xD0, 0xFA];
    main.extend(wait);
    main.extend(delay(cycles));
    main.extend([0xA9, a, 0xA2, x, 0x8D, 0x00, 0x20, 0x8E, 0x00, 0x20]);
    main.extend(wait);
    main.extend([0xA9, 0x10, 0x8D, 0x00, 0x20]);
    main.extend(wait);
    main.extend([0x4C, 0x15, 0xE0]);
    let irq = [0x48, 0x8D, 0x00, 0xE0, 0xA9, 0xFF, 0x8D, 0x01, 0x20, 0xE6, 0x30, 0x68, RTI];
    board(4, &main, &irq)
}

// The first whole tile of a line (dots 9-16) is not in the runs of tiles. Its address
// latches may only be left out when none moves A12: a rise or a fall not told is a rise
// not counted, and the IRQ a line or more late. Every cycle of a line is tried. (With the
// IRQ due at the next rise the PPU goes cycle by cycle and that tile is never whole.)

#[test]
fn mmc3_a_rise_in_the_first_tile() {
    for cycles in 2..118 {
        let rom = mmc3_there_and_back(0x00, 60, cycles, 0x10, 0x00);
        same_frame_by_frame("MMC3, $2000 = $10, 0", &rom, 9);
    }
}

#[test]
fn mmc3_a_fall_in_the_first_tile() {
    for cycles in 2..118 {
        let rom = mmc3_there_and_back(0x10, 60, cycles, 0x00, 0x10);
        same_frame_by_frame("MMC3, $2000 = 0, $10", &rom, 9);
    }
}

#[rustfmt::skip] // bytes by instruction
#[test]
fn a_picture_whose_tiles_and_colours_all_differ() {
    // $0000 to $27FF full of X ^ Y, 32 colours, then a still picture at each fine scroll: the
    // first tile of a line (dots 9-16) is drawn by itself, those after it in one run.
    for x in 0..8 {
        let mut main = after_start(&pokes(&[(0x2006, 0x00), (0x2006, 0x00)]));
        main.extend([
            0xA0, 0x28, 0xA2, 0x00, 0x84, 0x10,
            0x8A, 0x45, 0x10, 0x8D, 0x07, 0x20, 0xE8, 0xD0, 0xF7, 0x88, 0xD0, 0xF2,
        ]);
        main.extend(pokes(&[(0x2006, 0x3F), (0x2006, 0x00)]));
        main.extend([0xA2, 0x1F, 0x8A, 0x8D, 0x07, 0x20, 0xCA, 0x10, 0xF9]);
        main.extend(pokes(&[(0x2006, 0x00), (0x2006, 0x00), (0x2005, 0x28 | x), (0x2005, 0x35), (0x2001, 0x1E)]));
        let here = 0x8000 + main.len() as u16;
        main.extend([0x4C, here as u8, (here >> 8) as u8]);
        same_frame_by_frame("a picture of many colours", &rom(&main, &[RTI], &[RTI]), 13);
    }
}

/// loop: strobe; eight times LDA $4016, LDA $4017, kept at $0300 and $0310; INC $30, and so
/// many cycles more. In a picture that is on.
fn ports(cycles: usize) -> Vec<u8> {
    let mut wait = pokes(&[(0x4016, 0x01), (0x4016, 0x00)]);
    wait.extend([
        0xA2, 0x08, 0xAD, 0x16, 0x40, 0x9D, 0x00, 0x03, 0xAD, 0x17, 0x40, 0x9D, 0x10, 0x03, 0xCA,
        0xD0, 0xF1, 0xE6, 0x30,
    ]);
    wait.extend(delay(cycles));
    wait.extend([0x4C, 0x00, 0x81]);
    rom(&picture(60, 0, &wait), &[RTI], &[RTI])
}

#[test]
fn players_3_and_4_of_a_famicom() {
    for cycles in 2..9 {
        same_with("the expansion port's pads", &ports(cycles), 9, |system| {
            let mut pads = ExpansionPads::default();
            (pads.pads[0].buttons, pads.pads[1].buttons) = (0x95, 0x3A);
            system.board().expansion = Some(Box::new(pads));
        });
        same_with("the Hori adapter", &ports(cycles), 9, |system| {
            let mut adapter = HoriAdapter::new();
            for n in 0..4 {
                TapPort::player(&mut adapter.ports, n).buttons = 0x59 << n;
            }
            system.board().expansion = Some(Box::new(adapter));
        });
    }
}

#[test]
fn devices_that_look_at_the_ppu() {
    // The Zapper at the picture where the beam is, the paddle at the time of each signal,
    // which it keeps.
    for cycles in 2..9 {
        same_with("the Famicom's Zapper", &ports(cycles), 9, |system| {
            // (The picture's solid background is $1D: a white one here, which lights it.)
            let mut palette = grey_palette();
            palette[0x1D] = [255; 3];
            let mut zapper = Zapper::new(&system.board().ppu, &palette);
            zapper.aim = Some((120, 100));
            system.board().expansion = Some(Box::new(FamicomZapper { zapper }));
        });
        same_with("the Famicom's paddle", &ports(cycles), 9, |system| {
            let vaus = Vaus::new(system.board().ppu.timing.master_hz);
            system.board().expansion = Some(Box::new(VausFamicom { vaus, second: None }));
        });
    }
}

/// $0000 to $27FF full of X ^ Y, and 32 colours: with nothing drawn, $2006 at $0000 after.
#[rustfmt::skip] // bytes by instruction
fn filled() -> Vec<u8> {
    let mut p = pokes(&[(0x2006, 0x00), (0x2006, 0x00)]);
    p.extend([
        0xA0, 0x28, 0xA2, 0x00, 0x84, 0x10,
        0x8A, 0x45, 0x10, 0x8D, 0x07, 0x20, 0xE8, 0xD0, 0xF7, 0x88, 0xD0, 0xF2,
    ]);
    p.extend(pokes(&[(0x2006, 0x3F), (0x2006, 0x00)]));
    p.extend([0xA2, 0x1F, 0x8A, 0x8D, 0x07, 0x20, 0xCA, 0x10, 0xF9]);
    p.extend(pokes(&[(0x2006, 0x00), (0x2006, 0x00)]));
    p
}

/// `main`, then for ever `round`.
fn for_ever(mut main: Vec<u8>, round: &[u8]) -> Vec<u8> {
    let here = 0xE000 + main.len() as u16;
    main.extend(round);
    main.extend([0x4C, here as u8, (here >> 8) as u8]);
    main
}

#[test]
fn writes_to_vram_while_it_is_drawn() {
    // The picture on, and STX $2007 for ever, each so many cycles after the last.
    for cycles in [20, 33, 47, 111, 112, 113] {
        let mut main = after_start(&filled());
        main.extend(pokes(&[(0x2001, 0x1E)]));
        let mut round = vec![0x8E, 0x07, 0x20];
        round.extend(delay(cycles));
        let rom = board(4, &for_ever(main, &round), &[RTI]);
        same_frame_by_frame("STX $2007 in the picture", &rom, 12);
    }
}

#[test]
fn mmc2_and_mmc4_switched_by_the_tiles() {
    // Every tile in the nametables, $FD and $FE among them, and a bank for each latch.
    for mapper in [9, 10] {
        for (control, x, y) in [(0x00, 0, 0), (0x10, 3, 50), (0x08, 77, 120)] {
            let mut main = after_start(&filled());
            main.extend(pokes(&[
                (0xB000, 0),
                (0xC000, 1),
                (0xD000, 1),
                (0xE000, 0),
                (0x2000, control),
                (0x2005, x),
                (0x2005, y),
                (0x2001, 0x1E),
            ]));
            let rom = board(mapper, &for_ever(main, &[]), &[RTI]);
            let name = format!("mapper {mapper}, $2000 = {control:02X}");
            same_frame_by_frame(&name, &rom, 13);
            same_at_odd_stops(&name, &rom, 12, 40);
        }
    }
}

#[test]
fn mmc5_status_and_irq_in_the_picture() {
    // LDA $5204, kept, with nothing written to the PPU since the frame began.
    for cycles in 2..22 {
        let main = in_the_picture(cycles, &[0xAD, 0x04, 0x52, 0x85, 0x40]);
        same_frame_by_frame("MMC5, LDA $5204", &board(5, &main, &[RTI]), 5);
    }
    // The IRQ of a line, while the program counts in $31: LDA $5204 lets it go, and the
    // count is kept, which tells when it came.
    for line in [1, 2, 60, 128, 200, 239] {
        let mut main = after_start(&pokes(&[
            (0x4017, 0x40),
            (0x5203, line),
            (0x5204, 0x80),
            (0x2001, 0x1E),
        ]));
        main.push(0x58); // CLI
        let irq = [
            0x48, 0xAD, 0x04, 0x52, 0xA5, 0x31, 0x85, 0x40, 0xE6, 0x30, 0x68, RTI,
        ];
        let rom = board(5, &for_ever(main, &[0xE6, 0x31]), &irq);
        same_frame_by_frame(&format!("MMC5, the IRQ of line {line}"), &rom, 8);
    }
}
