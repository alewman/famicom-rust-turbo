<!-- SPDX-License-Identifier: MIT -->
# Turbo on more than one core: design note

Status: design, 2026-11-28, written before the code. Turbo's rule does not change:
every observable identical to famicom-rust-fast, on any number of threads (the
charter allows deterministic threads in the fast tiers; threads are a capability the
host chooses, not a concession).

## Why

On the New 3DS, turbo with every single-core step so far runs Super Tilt Bro (PAL) at
0.37x real time, exactly. Leaving the APU's work and the picture's composition out
entirely (feature `ablation`, measurement only) still only reaches 0.51x: most of the
time (about 73%) is the CPU, the bus and the board per cycle, and the PPU's fetches,
sprite evaluation and scrolling. One core does not reach real time exactly. The New 3DS
has more: core 0 (the application's), core 1 (shared with the system, a time limit set
by `APT_SetAppCpuTimeLimit`) and, on the New 3DS only, core 2 for the application.

## The idea

Catch-up already separates the CPU from the PPU in time: between sync points the PPU's
work is pending, and `run_to(t)` in pieces gives the same PPU as `run_to(t)` once (the
property the step-2 gate proves: 1,134 of 1,134 on the Linux machine, every chunking the
scheduler chooses). So the pending work can be done **on another core while the CPU
runs**: the CPU thread publishes how far the PPU may go, a worker runs it there, and the
CPU thread waits only at a sync point, where it needs the PPU caught up anyway.

Projected, from the 3DS's shares (to be measured, not trusted): the PPU's whole share
(roughly 35-40% of today's time) overlapped with the rest leaves the CPU thread about
60% of today's work: about x1.6, around 0.6x real time. The APU's synthesis on a third
core (its timing stays on the CPU thread) takes off most of its 19%: around 0.75-0.8x.
Single-core work on what stays on each core comes on top. Real time on the New 3DS is
plausible, not certain; this is the step that finds out.

## Who owns what

The hazard is two threads touching the same thing. In a catch-up run (`begin_catch_up`'s
conditions: a passive board, standard controllers, nothing else plugged), today:

| Shared thing | Touched by the CPU side | Touched by the PPU while it runs |
| --- | --- | --- |
| The `Ppu` | registers ($2000-$3FFF), OAM DMA's $2004 writes, `ppu.nmi` every cycle, `ppu.frame` after every instruction (`run_frames`), `&Ppu` passed to the controllers | everything |
| The cartridge (`ppu.cart`) | `cpu_read` ($4020-$7FFF: PRG RAM), `cpu_write` (every write: MMC1 times them all), `m2` (NES-EVENT), ROM reads (already a board copy, `prg_rom_pages`) | `ciram_a10` and `ppu_read` (CHR, mirroring, four-screen VRAM) |

The design makes each of these single-owner while the worker runs:

1. **The PPU's outputs the CPU side reads every cycle are copied to the board at sync
   points.** `nmi` and `frame` change only at the PPU events `next_due` already names
   (vblank set and clear, frame start, delayed register effects), and the CPU side
   catches the PPU up at each. The board keeps `nmi` and `frame` as of the last sync;
   `run_frames` reads the board's.
2. **The PPU fetches CHR through a view, not the cartridge.** A passive board's PPU side
   is lookups (`ppu_passive`): `chr[chr_offsets[a >> 10] + (a & 0x3FF)]`, the mirroring's
   CIRAM A10, four-screen VRAM. A new connector method gives a copy of the offsets and
   mirroring and a pointer to the CHR and VRAM bytes (`chr_view`); the PPU reads through
   it while a run is in catch-up. It is taken at every sync point (bank and mirroring
   changes are CPU writes at $8000-$FFFF, already sync points; CHR RAM and four-screen
   VRAM are written only through $2007, a register access, a sync point). The cartridge
   object itself is then touched by the CPU side only.
3. **Everything else on the CPU side that touches the PPU is a sync point.** Register
   accesses (already), OAM DMA (the whole DMA, joined), $4016/$4017 accesses and the
   cycles where a strobe or an output-enable is pending (the controllers are passed
   `&Ppu`; standard ones ignore it, but a reference to memory another thread is writing
   is not allowed even unread).
4. **At a sync point the CPU thread joins**: it publishes the target, waits until the
   worker reports the PPU there, and only then touches the PPU (or the view's source)
   itself; the worker does nothing until the target moves again. At the end of every run
   call it joins, so callers, traces and save states see the PPU caught up, as now.

## The worker

- One thread per board, started the first time a run asks for it and parked between run
  calls; `System` owns it and stops it on drop.
- The CPU thread publishes a target every so many CPU cycles (not every cycle: the shared
  line would bounce between the cores) and at every sync point. The target is a time no
  later than the CPU's own: the PPU's work up to the CPU's time is already decided
  (register writes and bank writes take effect at their own time, which the CPU has not
  reached).
- The 3DS has no 64-bit atomics (`target_has_atomic` is 8, 16, 32): times are published
  as 32-bit offsets from a base fixed at the last join (a run between joins is at most a
  few frames' ticks, far below 2^32).
- Waiting is spinning (a core of its own on the 3DS; on the desktop, the test machine).
- The PPU is reached through a raw pointer from the worker; the protocol (the CPU thread
  never forms a reference to the PPU or the view's source while the worker may run) is
  the soundness argument, written at the type that holds it.

## The 3DS

- The worker on core 2 (New 3DS: the application may use it); core 1 needs
  `APT_SetAppCpuTimeLimit` and is shared with the system, so it is the fallback for the
  old 3DS, where only cores 0 and 1 exist.
- `osSetSpeedupEnable(true)` as now (804 MHz and the L2 cache, which the cores share).
- The CPU thread's working set (RAM, the PRG copy, the CPU) and the PPU's (CHR, CIRAM,
  OAM, the picture) are disjoint, so the L1s do not fight; the target and the reported
  progress share a line only at publish and join.

## The proof

Nothing new is allowed to differ: the gate is the same (`scripts/turbo-gate.sh`, the
Linux machine's tables, `--observable`), run with the worker on, and the save states
stay byte-identical and interchangeable. Threads add ways to be wrong, so the seeded
faults gain theirs:

- a join that does not wait (the CPU reads `nmi` before the PPU has run to the event);
- a stale view (the view not retaken after a bank write);
- a published target ahead of the CPU's time.

Each must be caught. A threaded run is also compared with a single-threaded one of the
same build on the whole table, every case, so a difference that only threading makes
shows even where the oracle's coverage is thin.

## Order of work

1. The board keeps `nmi` and `frame` (single-threaded; gate).
2. The CHR view (single-threaded: it is also a single-core gain, no virtual call per
   fetch; gate, the seeded stale-view fault).
3. The worker on the desktop: the threaded gate, the threaded-against-unthreaded
   comparison, the thread faults, an A/B.
4. The worker on the 3DS (core 2), checked in Azahar for function, timed on the device.
5. The APU's synthesis on a third core: the same pattern for the APU's output path.
