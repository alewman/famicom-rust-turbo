#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Random MMC3 programs: PPU and MMC3 register writes at any dot, judged against the oracle.

    python3 scripts/make_mmc3_random.py [DIR]      (default external/mmc3-random)

Writes DIR/f0.nes ... f59.nes and DIR/cases.tsv, a table for
`CASES=DIR/cases.tsv scripts/turbo-gate.sh`; scripts/ladder.sh runs it as a rung. Our
own programs, no game's code. The seeds are fixed (the program's number) and the whole
set's SHA-1 is checked, so a Python whose `random` differs fails here, loudly, and does
not quietly test something else.

Why: the test ROMs, the games and the probes write these registers where a programmer
would, in vblank or just after a split. The bounds turbo keeps for MMC3's IRQ
(`Ppu::a12_rise_bound`, `Mmc3Board`) must hold wherever a write falls: inside the sprite
fetches, with 8x16 sprites from either table, with rendering switched mid-line, with the
IRQ's latch, reload and disable inside a span the PPU has not run yet.

A program sets up OAM, turns rendering and the IRQ on, then runs about 13 KiB of
unrolled code again and again: a delay of 1-255 loops, a few NOPs, one register write. It
draws its kinds of write, its values of $2000 and its longest delay once, so some programs
are only about the IRQ's registers and others mix everything. The IRQ handler
acknowledges and, in most, enables again. Every sixth runs on a PAL console.
"""

from __future__ import annotations

import hashlib
import random
import sys
from pathlib import Path

PROGRAMS = 60
SLICES = 300
SHA1 = "cdb43958be414e6b243fa1247acb08ca32a927ad"

#: Kinds of write a program draws from: c $2000, m $2001, i the IRQ's registers, v $2006,
#: s $2005, d $2007, b a bank (and at times the mirroring), o OAM DMA, r a PPU register read.
KINDS = ("cmi", "cmiv", "ib", "cmivbdso", "i", "cmivbdsor")
#: Values of $2000 a program draws from.
CTRLS = (
    [0x00, 0x08],
    [0x08, 0x20, 0x28],
    [0x08, 0x10, 0x18],
    [0x00, 0x08, 0x10, 0x18, 0x20, 0x30, 0x88, 0xA0],
)


def sta(value: int, address: int) -> bytes:
    """lda #value, sta address."""
    return bytes([0xA9, value & 0xFF, 0x8D, address & 0xFF, address >> 8])


def write(r: random.Random, kind: str, ctrls: list[int]) -> bytes:
    """One random register write (or read) of this kind."""
    if kind == "c":
        return sta(r.choice(ctrls), 0x2000)
    if kind == "m":
        return sta(r.choice([0x1E, 0x1E, 0x1E, 0x18, 0x08, 0x10, 0x00]), 0x2001)
    if kind == "i":
        which = r.randrange(5)
        if which == 0:
            return sta(r.choice([0, 0, 1, 2, 5, 20, 60]), 0xC000)  # the latch
        return sta(0, {1: 0xC001, 2: 0xE000}.get(which, 0xE001))  # reload, off, on
    if kind == "v":
        return sta(r.getrandbits(6), 0x2006) + sta(r.getrandbits(8), 0x2006)
    if kind == "s":
        return sta(r.getrandbits(8), 0x2005) + sta(r.getrandbits(8), 0x2005)
    if kind == "d":
        return sta(r.getrandbits(8), 0x2007)
    if kind == "b":
        code = sta(r.randrange(6) | (r.getrandbits(1) << 7), 0x8000)
        code += sta(r.getrandbits(8), 0x8001)
        return code + sta(r.getrandbits(1), 0xA000) if r.random() < 0.3 else code
    if kind == "o":
        return sta(2, 0x4014)
    return bytes([0xAD, r.choice([2, 2, 4, 7]), 0x20])  # lda $2002, $2004 or $2007


def program(seed: int) -> bytes:
    r = random.Random(seed)
    code = bytearray([0x78, 0xD8, 0xA2, 0xFF, 0x9A])  # sei, cld, ldx #$FF, txs
    code += sta(0, 0x2000) + sta(0, 0x2001) + sta(0x40, 0x4017) + sta(0, 0xE000)
    code += bytes([0x2C, 0x02, 0x20, 0x10, 0xFB] * 2)  # two vblanks: bit $2002, bpl
    # OAM's page from $F800: ldx #0; lda $F800,x; sta $0200,x; inx; bne
    code += bytes([0xA2, 0, 0xBD, 0, 0xF8, 0x9D, 0, 2, 0xE8, 0xD0, 0xF7])
    code += sta(2, 0x4014) + sta(r.choice([0x08, 0x10, 0x20, 0x28, 0x00]), 0x2000)
    code += sta(0x1E, 0x2001)
    code += sta(r.randrange(8), 0xC000) + sta(0, 0xC001) + sta(0, 0xE001) + b"\x58"  # cli
    loop = 0xC000 + len(code)
    ctrls = r.choice(CTRLS)
    kinds = r.choice(KINDS)
    longest = r.choice([20, 120, 255])
    while len(code) < 0x3500:
        code += bytes([0xA2, r.randrange(1, longest + 1), 0xCA, 0xD0, 0xFD])  # ldx, dex, bne
        code += bytes([0xEA] * r.randrange(4))
        if r.random() < 0.5:
            code += bytes([0xA5, 0])  # lda $00: an odd number of cycles
        code += write(r, r.choice(kinds), ctrls)
    code += bytes([0x4C, loop & 0xFF, loop >> 8])
    irq = 0xC000 + len(code)
    code += b"\x48" + sta(0, 0xE000)  # pha, acknowledge
    if r.random() < 0.8:
        code += sta(0, 0xE001)
    code += b"\x68\x40"  # pla, rti
    assert len(code) < 0x3800

    rti = 0xC000 + len(code) - 1
    prg = bytearray(0x8000)
    prg[0x4000 : 0x4000 + len(code)] = code
    prg[0x7800:0x7900] = bytes(
        r.choice([r.randrange(240), 100, 104, 255]) if i % 4 == 0 else r.getrandbits(8)
        for i in range(256)
    )
    prg[0x7FFA:] = bytes([rti & 0xFF, rti >> 8, 0x00, 0xC0, irq & 0xFF, irq >> 8])
    header = b"NES\x1a" + bytes([2, 4, 0x40 | r.getrandbits(1), 0]) + bytes(8)
    return header + prg + r.randbytes(0x8000)


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else root / "external/mmc3-random"
    out.mkdir(parents=True, exist_ok=True)
    programs = [program(seed) for seed in range(PROGRAMS)]
    digest = hashlib.sha1(b"".join(programs)).hexdigest()
    if digest != SHA1:
        print(f"the programs' SHA-1 is {digest}, not {SHA1}: another `random`?", file=sys.stderr)
        return 1
    lines = ["# name\tslices\trom\targuments"]
    for seed, rom in enumerate(programs):
        path = out / f"f{seed}.nes"
        path.write_bytes(rom)
        pal = "\t--machine pal" if seed % 6 == 5 else ""
        lines.append(f"mmc3-random/f{seed}\t{SLICES}\t{path}{pal}")
    (out / "cases.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{out / 'cases.tsv'}: {PROGRAMS} programs")
    return 0


if __name__ == "__main__":
    sys.exit(main())
