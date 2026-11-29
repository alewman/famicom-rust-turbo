#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Turbo's own probe ROMs, assembled here (no cc65): cases the test-ROM collections
do not have, aimed at what catch-up can get wrong.

    python3 scripts/make_turbo_probes.py [DIR]   (default external/probes)

turbo-cnrom-split.nes (CNROM, mapper 3, two 8 KiB CHR banks): bank 0's tile 0 is
solid colour 1 (red), bank 1's solid colour 2 (green); the whole nametable is tile 0.
Each frame: wait for vblank ($2002), select bank 0, spin a timed loop that touches
no PPU register, select bank 1 mid-screen. The picture is red above the switch and
green below. A catch-up that does not bring the PPU up to the write before the bank
changes (`ppu_passive`'s contract) draws it all green: the case
`turbo_seeded_faults.py`'s catchup-no-bank-sync needs, which no collection ROM has
(theirs switch banks in vblank, or just after a $2002 read, which catches up anyway).

The listing (address: bytes  source):

    C000: 78        sei
    C001: D8        cld
    C002: A2 FF     ldx #$FF
    C004: 9A        txs
    C005: A9 00     lda #0
    C007: 8D 00 20  sta $2000        ; NMI off
    C00A: 8D 01 20  sta $2001        ; rendering off
    C00D: 2C 02 20  bit $2002        ; two vblanks: the PPU warms up
    C010: 10 FB     bpl $C00D
    C012: 2C 02 20  bit $2002
    C015: 10 FB     bpl $C012
    C017: A9 3F     lda #$3F         ; palette 0: black, red, green, blue
    C019: 8D 06 20  sta $2006
    C01C: A9 00     lda #$00
    C01E: 8D 06 20  sta $2006
    C021: A9 0F     lda #$0F
    C023: 8D 07 20  sta $2007
    C026: A9 16     lda #$16
    C028: 8D 07 20  sta $2007
    C02B: A9 2A     lda #$2A
    C02D: 8D 07 20  sta $2007
    C030: A9 12     lda #$12
    C032: 8D 07 20  sta $2007
    C035: A9 20     lda #$20         ; nametable 0 and its attributes: all 0
    C037: 8D 06 20  sta $2006
    C03A: A9 00     lda #$00
    C03C: 8D 06 20  sta $2006
    C03F: A2 04     ldx #4
    C041: A0 00     ldy #0
    C043: 8D 07 20  sta $2007
    C046: C8        iny
    C047: D0 FA     bne $C043
    C049: CA        dex
    C04A: D0 F7     bne $C043
    C04C: 8D 05 20  sta $2005        ; scroll 0, 0
    C04F: 8D 05 20  sta $2005
    C052: A9 0A     lda #$0A         ; background on, left column too
    C054: 8D 01 20  sta $2001
    C057: 2C 02 20  bit $2002        ; main: wait for vblank
    C05A: 10 FB     bpl $C057
    C05C: A9 00     lda #0
    C05E: 8D F0 FF  sta $FFF0        ; CHR bank 0 (the table byte is 0: no conflict)
    C061: A0 0C     ldy #12          ; about 15,400 cycles: to mid-screen
    C063: A2 00     ldx #0
    C065: CA        dex
    C066: D0 FD     bne $C065
    C068: 88        dey
    C069: D0 FA     bne $C065
    C06B: A9 01     lda #1
    C06D: 8D F1 FF  sta $FFF1        ; CHR bank 1, mid-screen (the table byte is 1)
    C070: 4C 57 C0  jmp $C057
    C073: 40        rti              ; NMI and IRQ (neither is enabled)
    FFF0: 00 01                      ; the bank table
    FFFA: 73 C0 00 C0 73 C0          ; NMI, RESET, IRQ

turbo-oam-read-late.nes (NROM): OAM filled so no sprite is in range on any line
(each sprite's Y $F0-$FF, varied by its number; the other bytes their address), the
background and sprites on, then $2004 read without end. With no sprite to copy,
evaluation is done by about dot 193, and on the dots after it the OAM bus shows
OAM at the evaluation's address, stepped a sprite each two dots: each read's value
is that sprite's Y. That is what the PPU's batching computes in closed form
(`evaluation_done_to`), and what `turbo_seeded_faults.py`'s eval-done-unstepped
needs to be seen; no collection ROM reads $2004 there.

    C000: 78        sei
    C001: D8        cld
    C002: A2 FF     ldx #$FF
    C004: 9A        txs
    C005: A9 00     lda #0
    C007: 8D 00 20  sta $2000
    C00A: 8D 01 20  sta $2001
    C00D: 2C 02 20  bit $2002        ; two vblanks
    C010: 10 FB     bpl $C00D
    C012: 2C 02 20  bit $2002
    C015: 10 FB     bpl $C012
    C017: A9 00     lda #0
    C019: 8D 03 20  sta $2003
    C01C: A2 00     ldx #0
    C01E: 8A        txa              ; OAM byte X
    C01F: 29 03     and #3
    C021: D0 07     bne $C02A
    C023: 8A        txa              ; a Y: $F0 | sprite number's low bits
    C024: 4A        lsr
    C025: 4A        lsr
    C026: 09 F0     ora #$F0
    C028: D0 01     bne $C02B
    C02A: 8A        txa              ; the others: the address
    C02B: 8D 04 20  sta $2004
    C02E: E8        inx
    C02F: D0 ED     bne $C01E
    C031: A9 18     lda #$18         ; background and sprites on
    C033: 8D 01 20  sta $2001
    C036: AD 04 20  lda $2004        ; 16 times
    ...
    C066: 4C 36 C0  jmp $C036
    C069: 40        rti
    FFFA: 69 C0 00 C0 69 C0

turbo-apu-quiet.nes (NROM): the APU's quiet stretches, which turbo runs in closed form
(`skip_quiet`), long and short, ending on odd and on even APU cycles, with timers firing
and samples falling due inside them, heard in the sound. Pulse 1 (its period low byte
changed each time round), pulse 2 and noise play steadily; every 256 times round the
triangle (period $1C, a timer that fires every 29 cycles) is started with a linear
counter of 4, which runs out a few quarter frames later. Each time round, a delay of
5 cycles times a count that steps 1 to 64 (so the stretch lengths take both parities),
then a $4015 read (a sync point: the stretch ends there). No collection ROM stresses
this: apu-skip-past-triangle and apu-skip-parity were caught only by three demos'
sound (the Linux machine's gate of steps 5-6). Assembled by `assemble` below.
"""

from __future__ import annotations

import sys
from pathlib import Path

CNROM_SPLIT_CODE = bytes.fromhex(
    "78 D8 A2FF 9A A900 8D0020 8D0120"
    " 2C0220 10FB 2C0220 10FB"
    " A93F 8D0620 A900 8D0620"
    " A90F 8D0720 A916 8D0720 A92A 8D0720 A912 8D0720"
    " A920 8D0620 A900 8D0620"
    " A204 A000 8D0720 C8 D0FA CA D0F7"
    " 8D0520 8D0520 A90A 8D0120"
    " 2C0220 10FB A900 8DF0FF"
    " A00C A200 CA D0FD 88 D0FA"
    " A901 8DF1FF 4C57C0 40".replace(" ", "")
)


def cnrom_split() -> bytes:
    prg = bytearray(0x4000)
    prg[0 : len(CNROM_SPLIT_CODE)] = CNROM_SPLIT_CODE
    assert len(CNROM_SPLIT_CODE) == 0x74, hex(len(CNROM_SPLIT_CODE))
    prg[0x3FF0:0x3FF2] = b"\x00\x01"
    prg[0x3FFA:0x4000] = bytes([0x73, 0xC0, 0x00, 0xC0, 0x73, 0xC0])
    chr_rom = bytearray(0x4000)
    chr_rom[0x0000:0x0008] = b"\xff" * 8  # bank 0, tile 0: plane 0 set: colour 1
    chr_rom[0x2008:0x2010] = b"\xff" * 8  # bank 1, tile 0: plane 1 set: colour 2
    header = b"NES\x1a" + bytes([1, 2, 0x30, 0x00]) + bytes(8)
    return header + bytes(prg) + bytes(chr_rom)


OAM_READ_LATE_CODE = bytes.fromhex(
    "78 D8 A2FF 9A A900 8D0020 8D0120"
    " 2C0220 10FB 2C0220 10FB"
    " A900 8D0320 A200"
    " 8A 2903 D007 8A 4A 4A 09F0 D001 8A 8D0420 E8 D0ED"
    " A918 8D0120".replace(" ", "")
) + bytes.fromhex("AD0420") * 16 + bytes.fromhex("4C36C0 40")


def oam_read_late() -> bytes:
    prg = bytearray(0x4000)
    prg[0 : len(OAM_READ_LATE_CODE)] = OAM_READ_LATE_CODE
    assert len(OAM_READ_LATE_CODE) == 0x6A, hex(len(OAM_READ_LATE_CODE))
    prg[0x3FFA:0x4000] = bytes([0x69, 0xC0, 0x00, 0xC0, 0x69, 0xC0])
    chr_rom = bytearray(0x2000)
    header = b"NES\x1a" + bytes([1, 1, 0x00, 0x00]) + bytes(8)
    return header + bytes(prg) + bytes(chr_rom)


def assemble(program: list) -> bytes:
    """A list of byte ints, ("label", name), ("bne", name) (a relative branch) and
    ("jmp", name) (absolute), placed at $C000."""
    labels, size = {}, 0
    for item in program:
        if isinstance(item, tuple) and item[0] == "label":
            labels[item[1]] = 0xC000 + size
        elif isinstance(item, tuple):
            size += 2 if item[0] == "bne" else 3
        else:
            size += 1
    out = bytearray()
    for item in program:
        here = 0xC000 + len(out)
        if isinstance(item, tuple) and item[0] == "label":
            continue
        if isinstance(item, tuple) and item[0] == "bne":
            offset = labels[item[1]] - (here + 2)
            assert -128 <= offset <= 127, item
            out += bytes([0xD0, offset & 0xFF])
        elif isinstance(item, tuple) and item[0] == "jmp":
            out += bytes([0x4C, labels[item[1]] & 0xFF, labels[item[1]] >> 8])
        else:
            out.append(item)
    return bytes(out)


def sta(address: int) -> list:
    return [0x8D, address & 0xFF, address >> 8]


def lda(value: int) -> list:
    return [0xA9, value]


APU_QUIET_PROGRAM = (
    [0x78, 0xD8, 0xA2, 0xFF, 0x9A]  # sei, cld, ldx #$FF, txs
    + lda(0x00) + sta(0x2000) + sta(0x2001)  # NMI and rendering off
    + lda(0x0F) + sta(0x4015)  # pulse 1, pulse 2, triangle, noise on
    + lda(0x40) + sta(0x4017)  # 4-step frame counter, its IRQ off
    + lda(0xBF) + sta(0x4000)  # pulse 1: duty 2, length halted, volume 15
    + lda(0x01) + sta(0x4003)  # pulse 1: period high 1, a length
    + lda(0x7F) + sta(0x4004)  # pulse 2: duty 1, length halted, volume 15
    + lda(0x30) + sta(0x4006)
    + lda(0x02) + sta(0x4007)
    + lda(0x3F) + sta(0x400C)  # noise: length halted, volume 15
    + lda(0x04) + sta(0x400E)
    + lda(0x08) + sta(0x400F)
    + [0xA0, 0x00]  # ldy #0: times round
    + [("label", "loop"), 0x98, ("bne", "steady")]  # tya; bne: the triangle only at 0
    + lda(0x04) + sta(0x4008)  # triangle: linear counter 4, counting down
    + lda(0x1C) + sta(0x400A)  # period low $1C
    + lda(0x08) + sta(0x400B)  # period high 0, a length; the linear counter reloads
    + [("label", "steady"), 0x98, 0x0A]  # tya, asl
    + sta(0x4002)  # pulse 1's period low byte
    + [0x98, 0x29, 0x3F, 0xAA, 0xE8]  # tya, and #$3F, tax, inx: 1-64
    + [("label", "delay"), 0xCA, ("bne", "delay")]  # dex, bne: 5 cycles a time
    + [0xAD, 0x15, 0x40]  # lda $4015: the stretch ends
    + [0xC8, ("jmp", "loop"), ("label", "vector"), 0x40]  # iny, jmp; rti
)


def apu_quiet() -> bytes:
    code = assemble(APU_QUIET_PROGRAM)
    prg = bytearray(0x4000)
    prg[0 : len(code)] = code
    vector = 0xC000 + len(code) - 1  # the rti
    prg[0x3FFA:0x4000] = bytes([vector & 0xFF, vector >> 8, 0x00, 0xC0, vector & 0xFF, vector >> 8])
    chr_rom = bytearray(0x2000)
    header = b"NES\x1a" + bytes([1, 1, 0x00, 0x00]) + bytes(8)
    return header + bytes(prg) + bytes(chr_rom)


def main() -> int:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent / "external/probes"
    out.mkdir(parents=True, exist_ok=True)
    (out / "turbo-cnrom-split.nes").write_bytes(cnrom_split())
    print(out / "turbo-cnrom-split.nes")
    (out / "turbo-oam-read-late.nes").write_bytes(oam_read_late())
    print(out / "turbo-oam-read-late.nes")
    (out / "turbo-apu-quiet.nes").write_bytes(apu_quiet())
    print(out / "turbo-apu-quiet.nes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
