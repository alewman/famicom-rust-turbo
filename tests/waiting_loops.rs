// SPDX-License-Identifier: MIT
//! Turbo's bulk paths (loops that wait, plain cycles, $2007 writes with nothing drawn)
//! against the same program one instruction at a time, which takes none of the loops and
//! may stop anywhere: the whole state after each frame, byte for byte. The programs are
//! ours, a few bytes each: loops that read what no game in the case tables waits on.

use famicom_rust::{state::save_state, System};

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

fn same_frame_by_frame(name: &str, rom: &[u8], frames: u32) {
    let new = || {
        let machine = System::machine_for(rom).unwrap();
        System::from_rom(rom, machine, None).unwrap()
    };
    let (mut bulk, mut single) = (new(), new());
    for frame in 1..=frames {
        bulk.run_frames(1);
        while single.cpu.bus.ppu.frame < bulk.cpu.bus.ppu.frame {
            single.step();
        }
        assert_eq!(
            bulk.instructions, single.instructions,
            "{name}, frame {frame}"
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
