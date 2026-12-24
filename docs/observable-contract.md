<!-- SPDX-License-Identifier: MIT -->
# The NES's observable contract

The charter's rule for a turbo tier is **every observable identical to
`x-rust-fast`**. This page says what "observable" means for the Famicom / NES,
where each observable is measured, what is deliberately left out (the room turbo
uses), and how the gate checks it. Written 2026-11-27 with the gate's first run
(below); turbo had no fast path of its own then, so the run proves the gate, not a
speed-up.

## Observable

What software or the player can see. Each item is measured by fields the
lockstep trace already writes (`scripts/famicom_trace.py` documents the line;
`famicom-trace` writes the same), one line per slice (one `run_frames(1)`):

| Observable | Measured by |
| --- | --- |
| Every CPU bus access: address, value, direction, and its time | `bus` CRC and count: every CPU-bus cycle packed `t << 25 \| write << 24 \| address << 8 \| value`. The DMA's cycles (OAM, the DMC) are on that bus, so they are in it |
| Every interrupt as the CPU takes it (NMI; IRQ from the APU's frame counter, the DMC, a mapper) | The same `bus` CRC: an interrupt is its pushes and its vector fetch at the cycles they happen. A mapper IRQ a cycle early or late moves them |
| The CPU's registers and the time at each slice's end | `cyc`, `ins`, `pc`, `a`, `x`, `y`, `s`, `p` |
| The video output | `pic`: the 9-bit values (palette index and emphasis) of the whole picture; `rgb` too, with `--rgb` (the machine's colours) |
| The audio output | `snd`: every sample of the slice (`take_samples`, f64) and how many |
| What a peripheral sees or does | The suffixes the tracer writes for them (`rob ...` after the picture; `host ...` for the window's input) |
| The PlayChoice-10's supervisor | Its Z80's line (`z80`, its registers, `t` its T-states, `zbus` its bus CRC) and its screen |
| Save states | `famicom-state-roundtrip` (see below) |

## Not observable: the room turbo uses

| Left out | Why it may differ |
| --- | --- |
| The PPU's `v`, `t` and status registers at a slice's end (the line's `v X t Y st Z`) | Internal. Software reads status only through `$2002`, and every `$2002` read is a bus access with its value, already in `bus`. A catch-up PPU may stand anywhere between accesses |
| The PPU's own fetches (the PPU bus) | Nobody sees them unless a mapper acts on them; when one does (MMC3's A12, MMC2/4's latches, MMC5), the effect reaches the CPU as an IRQ, a bank or a value read, all observable |
| The APU stepping while nothing reads it | Its output is `snd`; its registers are seen only through `$4015` reads (in `bus`) and its IRQs (in `bus`) |

`famicom-lockstep --observable` compares lines without the run `v X t Y st Z` and
nothing else (a lone `t`, such as the Z80's T-states, stays). Its unit test pins
that.

## Save states

A turbo state is taken with every part caught up to the CPU, so what it holds is
famicom-rust-fast's state at that instruction boundary. The contract:

1. A state turbo saves, loaded into a fresh turbo console or one that has run
   elsewhere, continues exactly as the run that was not interrupted (every CPU-bus
   cycle, the picture, the audio, the registers, the clock): the inherited
   `famicom-state-roundtrip`, run on turbo.
2. The state turbo saves equals famicom-rust-fast's at the same boundary, byte
   for byte (`save_snapshot`, the body without header or compression), and each
   tier's state loads into the other and continues observably identically, so a
   host can move a state between the tiers: `scripts/turbo-states.sh`
   (`tools/state-equal`, which links both boards). Byte equality is stricter than
   the observable gate on purpose: a status bit no read returns passes the gate
   and fails here (checked 2026-11-27: "states differ" on every ROM tried).

## The gate

| Tool | What it does |
| --- | --- |
| `scripts/turbo-gate.sh` | Builds the oracle (famicom-rust-fast's `famicom-trace` at `scripts/oracle.env`'s `ORACLE_REV`, which must be in HEAD's history) and this tree's, runs a case table on both, compares on the observables. No Python, no cached traces: it runs anywhere the 3DS toolchain does |
| `famicom-lockstep --observable --cache DIR` | The same comparison against the reference's cached traces (famicom-python's, via the ladder's caches): on the Linux machine, it carries the proof back to the specification |
| `scripts/cases-turbo.tsv` | The targeted cases: where the CPU and the PPU touch mid-frame (`$2002` around vblank, NMI timing, sprite 0 and overflow, the DMC's DMA, interrupts, `nmi_sync`, scanline effects), from the existing tables, plus MMC3's IRQ tests (not in the NROM-only rung 2); the boards step 2 lets the PPU run late on (UxROM, CNROM, AxROM, MMC1 ROMs and demos); turbo's own probe |
| `scripts/make_turbo_probes.py` | Turbo's own probe ROMs, assembled in Python (no cc65), into `$PROBES`: `turbo-cnrom-split.nes`, a CNROM bank switch mid-screen with no PPU access before it (the only case that catches a bank write the PPU is not caught up before; the collections' ROMs switch in vblank or just after a `$2002` read). Both scripts make them first |
| `scripts/turbo-states.sh` | Save states: equal to the oracle's byte for byte at a mid-frame boundary, and interchangeable (each loads into the other), on every ROM of the case table |
| `scripts/turbo_seeded_faults.py` | The gate proves it can fail: one-line faults of the kind catch-up makes, each applied in a worktree of HEAD and run through the gate; and one change nobody can see, which must pass |

Why these places first: where the CPU and the PPU (or a mapper counting PPU A12,
or the DMC's DMA) touch each other mid-frame is where a catch-up goes wrong, by
running a part too early or too late (snes-python's `docs/port-settle.md`: a
catch-up that let the other chip see a value too soon).

## First run (2026-11-27, turbo `7f4c767` plus this gate, oracle famicom-rust-fast `63997c3`)

On the gaming PC (Windows, `JOBS=8`, `NES_TEST_ROMS` the christopherpow collection):

- `scripts/turbo-gate.sh`: **70 of 70** cases observably identical.
- `scripts/turbo_seeded_faults.py`: **6 of 6** as expected.
- `scripts/turbo-states.sh` (turbo `c28d937`, oracle `be989fb`), the table's 61
  ROMs and Super Tilt Bro: **62 of 62** equal and interchangeable (state at frame
  120 plus a spread cycle count, continued to frame 240).

| Seeded fault | Caught by |
| --- | ---: |
| `vbl-race-dot`: the `$2002` race window a dot late | 49 of 70 cases |
| `vbl-set-late`: the vblank flag set a dot late | 70 of 70 |
| `sprite0-right-edge`: sprite 0's hit lost at x 254 | 2 of 70 |
| `mmc3-a12-filter`: A12's filter one M2 fall short | 4 of 70 |
| `dmc-dma-late`: the DMC's DMA a cycle late | 24 of 70 |
| `internal-status-bit` (not a fault: a status bit no read returns) | passes, 0 of 70; the full trace differs in 70 of 70 |

**Thin spots.** Sprite 0 and MMC3 are caught by few cases (2 and 4). They are
caught, but a fast path in the sprite or the A12 logic should add cases that
exercise what it changes (games' status-bar splits, sprite-0 polling loops,
MMC3 games' IRQ splits), and the Linux machine's dump cases (rung 5, every board
class) should run with `--observable` before such a path is kept.

## On the Linux machine (where the reference's caches are)

The full ladder's lockstep tables, judged on the observables against the
reference's cached traces (paths as `scripts/ladder.sh` has them):

```text
cargo build --release --bin famicom-trace --bin famicom-lockstep
BIN=target/release EXT=external
$BIN/famicom-lockstep --cases scripts/cases.tsv          --cache $EXT/refcache         --observable
$BIN/famicom-lockstep --cases scripts/cases-machines.tsv --cache $EXT/refcache         --observable
$BIN/famicom-lockstep --cases $EXT/cases-rung5.tsv       --cache $EXT/refcache-mappers --observable
# ... and every other table the ladder runs, each with its own cache
```

`scripts/cases-turbo.tsv` has its own cache there, `external/refcache-turbo`:
the reference's traces of its cases (the MMC3 ones made with `scripts/lockstep.py`
against the reference, 12 of 12 identical on the full trace; the others copied
from `refcache`). The cases added since (the passive boards, turbo's own probe)
need theirs made the same way.

**First run there (2026-11-28, turbo `c28d937`, before step 2):** 14 tables,
**1,124 of 1,124** observably identical: `cases.tsv` 200, `cases-probes.tsv` 2,
`cases-rung5.tsv` 581, `cases-fds.tsv` 6, `cases-lagrange.tsv` 1, `cases-5b.tsv` 9,
`cases-559.tsv` 2, `cases-fds-auto.tsv` 3, `cases-machines.tsv` 33,
`cases-peripherals.tsv` 54, `cases-host.tsv` 36, `cases-vs.tsv` 66,
`cases-pc10.tsv` 61, `cases-turbo.tsv` 70. Reference famicom-python `b5dbd2f`
(`src/` = `b3dbf1b`, which the caches were built from; cores 6502-python `e73f471`,
ay8910-python `a3bb485`, ym2413-python `67fdb1e`, z80-python `b59c80b`); oracle
famicom-rust-fast `be989fb`; nes-test-roms `95d8f62`.
