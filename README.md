<!-- SPDX-License-Identifier: MIT -->
# famicom-rust-turbo

**Lineage:** famicom-python → famicom-rust → famicom-rust-fast → **famicom-rust-turbo** · fixes start in famicom-python and flow down by merges · [family charter](https://github.com/alewman/emulator-lineage/blob/main/docs/charter.md)

The turbo tier of the NES line: [famicom-rust-fast](https://github.com/alewman/famicom-rust-fast)'s
own code plus a scheduling and fast-path layer (event-driven scheduling,
catch-up, whole-line fast paths, batching) that hands over to the inherited
per-dot code whenever its conditions are not met. Upstream fixes reach the
fallback unchanged by merge; a fast path a fix made wrong fails the gate on the
cases it affects. The library keeps the name `famicom_rust`, so a host switches
to it by one dependency line.

**Why it exists.** The New Nintendo 3DS (one 804 MHz ARM11 core with its L2)
runs famicom-rust-fast exactly (the same checks, the same per-frame trace) but at
**0.194x real time** (Super Tilt Bro, 600 frames, 11.66 frames/s, famicom-3ds,
2026-11-27). The 3DS is the measured target that needs this tier; run-ahead is
the other (charter: "tiers exist only where a target needs them").

## The rule

Charter: **every observable identical to famicom-rust-fast**, plus the hardware
suites run directly. Catch-up changes the order things happen inside the
emulator, so a cycle-by-cycle trace cannot be the gate; the **observable
contract** is ([docs/observable-contract.md](docs/observable-contract.md)):

- every CPU bus access: address, value, direction, and the CPU cycle it is on;
- every interrupt as the CPU takes it (NMI, IRQ from the APU, the DMC and the mappers);
- the video output, frame by frame;
- the audio output, sample by sample;
- save states that load into a fresh console and continue identically.

Internal activity nobody can see (the PPU's fetches, the APU stepping while
unread) is not in it: that is the room turbo uses. famicom-rust-fast's lockstep
cases, cut down to these, are the gate; every gate also proves it can fail
(seeded faults). Approximations that change results are **concessions**: named
switches, off by default, each with a measured cost; the gate runs with them off
and that run is exact.

## Where catch-up goes wrong first

Where the CPU and the PPU touch each other mid-frame (the lesson of
snes-python's `docs/port-settle.md`, a catch-up that ran the other chip early):
`$2002` reads around vblank, sprite-zero hit, mapper IRQs counted from PPU A12
(MMC3), DMC DMA stealing cycles. Turbo's own suite targets these first, and
runs against the unchanged fork before any fast path lands, so the gate is
proven to pass before it is asked to judge.

## What is built

1. The observable contract and the gate: built 2026-11-27
   ([docs/observable-contract.md](docs/observable-contract.md),
   `scripts/turbo-gate.sh`, `scripts/cases-turbo.tsv`,
   `scripts/turbo_seeded_faults.py`); 70 of 70 targeted cases observably
   identical to the oracle on the unchanged fork, 6 of 6 seeded faults as
   expected; save states equal to the oracle's and interchangeable, 62 of 62
   ROMs (`scripts/turbo-states.sh`); the ladder's 13
   tables and turbo's, 1,124 of 1,124 observably identical to the reference's
   cached traces.
2. The catch-up scheduler: the PPU runs late where nothing can see it, caught
   up at register accesses, bank writes and predicted events, on the boards
   that say they are passive on the PPU side (docs/status.md). Built
   2026-11-28: 80 of 80 targeted cases, 9 of 9 seeded faults, 72 of 72 save
   states; x1.28 on the desktop.
3. The PPU in spans: a visible line's pixel dots, sprite dots and tile fetches
   run in loops of their own, and sprites off the line are skipped, with the
   per-dot PPU as the fallback.
4. The APU's quiet clocks counted and run later in one go, sample-exact.
5. MMC3 on the scheduler: its IRQ predicted from the PPU's A12, its PRG and CHR
   read without asking the cartridge each time. Idle loops run in bulk.
6. A prototype, off by default (feature `threads`): the PPU, and the APU's quiet
   clocks, on a second core ([docs/multicore-design.md](docs/multicore-design.md)).

What passed, and where each count is from:

| Check | Count | Commit, date |
| --- | --- | --- |
| The ladder with its 13 tables, one thread | green; 1,054 of 1,054 cases observably identical to the reference's traces | `5eb617f`, 2026-12-23 |
| 60 random MMC3 programs (register writes at any dot) and two probes | 62 of 62 | `e17dc49`, 2026-12-23 |
| The targeted cases, `scripts/turbo-gate.sh` | 87 of 87 | `32a3877`, 2026-12-23 |
| The same with the second core on | green, five rounds | `32a3877`, 2026-12-23 |
| Faults put in on purpose | 36 of 36 as expected | `e951f72`, 2026-11-29; not rerun as a whole since |
| Save states equal to the oracle's and interchangeable | 76 of 76 | `8d823b7`, 2026-12-05 |

Speed on one New 3DS, 600 frames, the same check as the desktop's:

| Game | famicom-rust-fast | Turbo, one thread | Turbo, second core on |
| --- | ---: | ---: | ---: |
| Super Tilt Bro (PAL, 50 Hz), at `52c7e37` | 11.66 frames/s (0.194x) | 32.36 | 50.21 (1.004x) |
| Super Mario Bros. 3 (MMC3), at `c51022e` | not in the record | 25.90 | 33.98 (0.565x) |

Both are of 2026-11-28; later steps were not timed on these two games in the
record. Each step is kept only if it passes the gate and measures faster on the
3DS as well as on the desktop; [docs/status.md](docs/status.md) has the steps,
[docs/not-kept.md](docs/not-kept.md) what did not pay.

## Not known, not covered

- "Identical" means identical to famicom-rust-fast, and through it to
  famicom-python. It says nothing by itself about a real console.
- The `threads` prototype is not sound under Rust's aliasing rules
  (the design note says where), and Miri has not been run. Until `32a3877` it
  also had a race at the end of a run, which could spoil the sound and the cycle
  count; ThreadSanitizer finds none since, on 700 frames of one game. The
  default build has no second thread.
- Until 2026-12-23 an MMC3 IRQ could be seen late when a game wrote the mapper's
  or the PPU's registers in mid-screen (`docs/status.md`). No game run here shows
  it. The random programs that found it are not run with `threads`, nor on the
  boards cloned from MMC3; save states taken inside such a moment are not tested.
- Speed is measured on one console, in a bench without display or sound output.

## Where the work runs

The desktop and 3DS timings, and the targeted gate, are made on a Windows PC
with WSL, the 3DS toolchain and a New 3DS. The full tables need the reference's
cached traces and the dumps they were made from, which are not in the repository;
[docs/status.md](docs/status.md) says for each count which machine ran it.

```text
cargo build --release
cargo test --release
```

The inherited ladder (`scripts/ladder.sh`) and its requirements are described
in famicom-rust-fast's README; `docs/status.md` holds this fork's counts.

## Licence

MIT ([LICENSE](LICENSE)). The files marked `MIT AND BSD-3-Clause` hold a few
tables and values from MAME's BSD-3-Clause files; [NOTICE.md](NOTICE.md) names
each with its copyright holders. No game, BIOS or trace is in the repository.
