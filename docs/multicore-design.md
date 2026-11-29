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

## What was built (2026-11-28 night, local)

| Step | Commit | State |
| --- | --- | --- |
| 1. The board keeps `nmi` and `frame` | `dcce516` | done; one thread unchanged (gate 80 of 80) |
| 2. The CHR view | `c106adf` | done; fault `chr-view-stale` caught; one thread within noise of before on the desktop |
| 3. The worker (feature `threads`) | `dea11fa`, faults `9df0c54` | prototype; gate with the worker on 80 of 80 three times, the NROM table 199 of 200 (AccuracyCoin's ROM not on the gaming PC); faults `thread-join-no-wait` (65 cases), `thread-dma-unjoined` (14), `thread-publish-ahead` (65) caught |
| 4. The worker on the 3DS | `1b13410` | the worker on core 2 through pthread-3ds; in Azahar (New 3DS mode) it ran, Super Tilt Bro's check 25C63A23 threaded, the threaded trace identical; not yet timed on the device |
| 5. The APU on a third core | not started | see below |

**Measured, desktop wall clock, 3000 frames, alternating:** Super Tilt Bro 1,597 frames/s
threaded against 1,095 on one thread (x1.46); quantum_disco_brothers 1,823 against 1,230
(x1.48); the same check every run. That is close to the x1.6 projected from overlapping
the PPU's share.

**What the first threaded gate found:** 17 of 80 differed. The DMA joined once at its
start, but its own reads publish (they go through `ppu_follow`), so the worker ran again
while the DMA's OAM writes touched the PPU from the CPU thread. Every PPU touch inside the
DMA now joins; the fault `thread-dma-unjoined` keeps it caught.

**One design change found on the way:** the worker never runs into a delayed register
effect (its target stays before `ppu_due`), so every event (the $2007 bus, NMI changes,
the frame count) happens on the CPU thread, joined. The CHR view is retaken only after
writes at $8000-$FFFF, so PRG RAM writes (frequent) need no join.

## Where the threaded time goes (2026-11-28, feature `wait-stats`)

A measuring feature, `wait-stats` (with `threads`), times the CPU thread's spins in joins,
labelled by join site, and the time the worker spends running the PPU.

**New 3DS, Super Tilt Bro (PAL), 600 frames, the PPU worker on core 2:** a run of
22,767 ms. The CPU thread waited 6,746 ms (30%) in 19,039 of 305,506 joins, and the
worker was busy 15,715 ms (69%). Each side has about 16 s of its own work, so with
perfect overlap the run would take about 16 s (about 37 frames/s, 0.75x real time). The
same build ran 18.99 frames/s on one thread and 26.35 threaded. Check 25C63A23, and the
trace is identical.

**The desktop (WSL), the same proportions, by site, 3,000 frames:**

| Site | Super Tilt Bro | quantum_disco_brothers |
| --- | ---: | ---: |
| All waits | 812 ms in 69,570 | 578 ms in 83,464 |
| A PPU event due (`ppu_follow`: vblank set, pre-render, frame start) | 702 ms in 5,950 | 551 ms in 4,786 |
| A cartridge write | 105 ms in 12,248 | 0 |
| PPU register writes, reads, DMA, the controllers | 4 ms | 26 ms |

The publish interval (8 to 128 CPU cycles) changes nothing measurable, so this is not
lag. The PPU's work is concentrated in the rendered lines, so the worker falls behind
there. The CPU thread then waits at the next event, about twice a frame: vblank (it needs
the NMI at its cycle) and the pre-render line.

Predicting the events' outputs on the CPU thread would not remove this wait. It would
only move it to the next real dependency: the NMI handler's `$2002` read (its sprite-0
and overflow bits need the frame rendered) or its OAM DMA. So the threaded time is bounded
by the PPU's work on the rendered lines plus the CPU's work outside them. What pays next:

1. **A lighter PPU on the rendered lines** (single-core and exact: whole-line or tile-wide
   background and sprite work where no access can land, as `pixel_span` does for the
   composition). It shortens the worker's backlog at vblank directly. With the PPU's
   work halved, the run would come close to the CPU thread's own 16 s.
2. **Then the CPU thread's own work** (the CPU, the bus, the APU): once the PPU is lighter,
   that is the bound.

## The critical path after the PPU's batching and the plain bus path (2026-11-28)

New 3DS, Super Tilt Bro, threaded, 600 frames: 38.20 frames/s without timers (0.764x).
The publish interval (64, 256, 1,024 CPU cycles) changes it by under 2%. With
`wait-stats`, the CPU thread waits 3.8 s of a 16.2 s run, 3.6 s of it at the vblank event,
about once a frame. The desktop shows the same shape, so it was measured there by line:
the waits are at lines 240 and 241, one a frame, with the worker about 47,000 dots (138
lines) behind. From a run's start to that wait the CPU thread takes about 340 us, and
the worker is busy only about 197 us of it.

What explains it: the CPU thread's cost per line is not even. Early in the frame the game
runs its logic (heavy instructions, register writes) and the worker keeps pace, often
idle for want of a target. Late in the frame the game spins in an idle loop of plain
RAM reads, cheap since the plain path, and the CPU thread races ahead. So the PPU's work
on the rendered lines is the critical path (about 16.3 ms a frame on the 3DS against a
budget of 20 ms at 50 Hz). Most of the rest (about 10 ms a frame on the 3DS) is serial
on the CPU thread after vblank: the NMI handler and the game logic before line 0 (the
PPU may never run ahead of the CPU), and the host's own work between frames (the bench
hashes the picture).

What pays next, in order:

1. **The PPU on the rendered lines**, still: the sprite fetches (dots 257-320), the other
   dots that still go one at a time, and the composition.
2. **The serial part after vblank**: the CPU's work there, and the host's per-frame work
   (a frontend can hand the picture over without hashing it).
3. **The PPU split across two workers** (the state machine on one, the composition on
   another, core 1 on the New 3DS with the application's time limit): the composition
   off the critical path. A larger change; measured before it is built.

## Soundness: what is left, and the options

At the machine level there is no data race: between a publish and a join the CPU thread
reads only the board's own copies (`ppu_nmi`, `ppu_frame`, `ppu_due`, the PRG copy) and
the cartridge, which the worker never touches (its fetches go through the view; events
stay on the CPU thread). The gate and the thread faults back that.

Rust's aliasing rules are stricter, and the prototype does not meet them:

1. the cartridge lives inside the PPU (`ppu.cart`): the worker's `&mut Ppu` covers the
   field while the CPU thread uses the cartridge;
2. more fundamentally, the PPU lives inside the `Board`, and the CPU thread runs every
   cycle inside methods holding `&mut Board`: a unique reference covering the PPU's bytes
   while the worker writes them. Moving the cartridge out alone does not fix this.

The options, for Aubrey:

- **A. The PPU behind a handle.** The PPU allocated outside the board, reached only
  through accessors (`board.ppu()` / `board.ppu_mut()`) that join when a worker may run.
  Sound, keeps the design; touches every PPU access in the crate, its binaries and tests
  (mechanical, gated).
- **B. The worker owns the PPU.** The CPU thread never holds the PPU; register accesses
  and the other sync points become messages the worker answers. Sound by construction,
  but a larger change to the board and slower at each sync point.
- **C. Keep it a measuring prototype** until the 3DS shows whether multi-core reaches
  real time at all, then do A.

C then A is the recommendation: the device decides whether the whole approach pays before
the crate-wide change is made.

## The APU on a third core: what it needs first

The APU's share (about 19% on the 3DS) is nearly all per cycle: the frame counter, the
channel timers, the mix when it changes and the running sum (`Apu::clock`). The filtering
to 44,100 Hz happens once per frame and is small. The CPU side reads the APU every cycle
(its IRQ output, the DMC's DMA requests, the get/put phase), so the APU cannot simply run
later. It needs the catch-up step the PPU had first: the APU runs only when observed
($4000-$4017 accesses), with its next IRQ and DMC times predicted (the frame counter's
next step; no deferral while the DMC is active, as a first, safe bound), the get/put phase
taken from the cycle's parity. That layer is exact by the same argument as the PPU's
(`clock()` in the same order, just later) and is gated the same way; a second worker can
then take the deferred work.
