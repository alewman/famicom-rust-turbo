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

## Plan

1. The observable contract and the gate: built 2026-11-27
   ([docs/observable-contract.md](docs/observable-contract.md),
   `scripts/turbo-gate.sh`, `scripts/cases-turbo.tsv`,
   `scripts/turbo_seeded_faults.py`); 70 of 70 targeted cases observably
   identical to the oracle on the unchanged fork, 6 of 6 seeded faults as
   expected; save states equal to the oracle's and interchangeable, 62 of 62
   ROMs (`scripts/turbo-states.sh`); on the Linux machine, the ladder's 13
   tables and turbo's, 1,124 of 1,124 observably identical to the reference's
   cached traces.
2. The catch-up scheduler: the PPU runs late where nothing can see it, caught
   up at register accesses, bank writes and predicted events, on the boards
   that say they are passive on the PPU side (docs/status.md). Built
   2026-11-28: 80 of 80 targeted cases, 9 of 9 seeded faults, 72 of 72 save
   states; x1.28 on the desktop. The APU still runs every cycle (step 4).
3. The PPU's whole-line fast path, the per-dot PPU as its fallback.
4. The APU in batches, sample-exact (the float operations in the same order),
   or else a named concession.

Each step is kept only if it passes the gate and measures faster on the 3DS
(famicom-3ds) as well as on the desktop.

## Where the work runs

Built and timed on the gaming PC (Windows, the 3DS toolchain, the New 3DS
over ftpd); gated in full on the Linux machine's `/data/emu`, where the ladder's
caches, dumps and tools are.

```text
cargo build --release
cargo test --release
```

The inherited ladder (`scripts/ladder.sh`) and its requirements are described
in famicom-rust-fast's README; `docs/status.md` holds this fork's counts.
