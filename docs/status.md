<!-- SPDX-License-Identifier: MIT -->
# Status

The turbo tier of the NES line: famicom-python → famicom-rust →
famicom-rust-fast → **famicom-rust-turbo**. Its rule: every observable identical
to famicom-rust-fast's (README: the observable contract). This page holds the
latest counts.

## Turbo (2026-12-23)

Forked from famicom-rust-fast `63997c3`; merged from it at `be989fb`. Two machines are named
below: the gaming PC (Windows with WSL, the 3DS toolchain, a New 3DS) and the Linux machine
(the reference's caches and dumps). The sections are a log, in the words of their day: "local"
and "not here" there mean then.

The latest gates, each at the commit it names:

| Gate | Count | Tree, date, machine |
| --- | --- | --- |
| `scripts/ladder.sh`, one thread: the 13 tables, AccuracyCoin, the random MMC3 programs | green; the tables 1,054 of 1,054 | `5eb617f`, 2026-12-23, the gaming PC |
| `scripts/turbo-gate.sh` | 87 of 87, twice | `32a3877`, 2026-12-23, the Linux machine |
| The gate with the worker on (feature `threads`) | green, five rounds | `32a3877`, 2026-12-23, the gaming PC |
| Save states, `scripts/turbo-states.sh` | 76 of 76 | `8d823b7`, 2026-12-05, the gaming PC |
| `scripts/turbo_seeded_faults.py`, run whole | 36 of 36 as expected | `e951f72`, 2026-11-29, the Linux machine; the later steps' own faults were run one at a time |

What changed after `e951f72`: sprite evaluation skips sprites off the line (`b7329c0`), MMC3's
IRQ bound (`d6d9d6d`, `e17dc49`, below), MMC3's CHR read through the view (`8d823b7`), and a
race in the worker (`32a3877`): one held up at the end of a run could take the last run's
target with the next run's zeroed claim, so both threads ran the APU and the sound and the
cycle count went wrong. It needed the feature `threads`, which is off by default, and was in
the public main `8f582bf`. ThreadSanitizer, 700 frames of one commercial NROM game: 26 reports
before, none after, twice (`scripts/threads-race.sh` does it on the probes).

### Step 2: the catch-up scheduler (`3e89e42`; pushed with its Linux run, `dc37416`)

Inside `System`'s run calls the PPU runs late and is caught up only when something
can see it: a PPU register access, a CPU write at $8000-$FFFF, and `Ppu::next_due`
(NMI set and cleared, the frame count, the next delayed register effect). Only on
boards that say `ppu_passive` (Banked, so NROM; UxROM, CNROM, AxROM, MMC1) with
standard controllers, no expansion device, no Vs. mainboard; everything else keeps
the per-cycle path. Each run call ends caught up.

| Step | Command | Count (gaming PC, `JOBS=8`, turbo `3e89e42`, oracle `be989fb`) |
| --- | --- | --- |
| The targeted cases | `scripts/turbo-gate.sh` | 80 of 80 observably identical |
| Seeded faults | `scripts/turbo_seeded_faults.py` | 9 of 9 as expected (8 caught; the internal change passes, the full trace differs in 80 of 80) |
| Save states | `scripts/turbo-states.sh` | 72 of 72 equal and interchangeable |
| The ladder's 13 tables and turbo's, `--observable` | on the Linux machine (below) | 1,134 of 1,134 (turbo `e9ba680`, 2026-11-28) |
| Speed, WSL on the gaming PC | `famicom-bench`, Super Tilt Bro, 3000 frames, 5 alternating rounds | median 793 frames/s against famicom-rust-fast's 619: x1.28, the same check every round |
| Speed, New 3DS (804 MHz + L2) | famicom-3ds, Super Tilt Bro, 600 frames | 14.08 frames/s, 0.234x real time, against famicom-rust-fast's 11.66 (0.194x): x1.21; check 25C63A23 and the per-frame trace identical to the desktop's |

Seeded faults of the scheduler's own: a catch-up three dots late (65 of 80 cases),
no catch-up before a bank write (the probe, 1 of 80), vblank's start not a catch-up
time (23 of 80). Dropping the vblank clear instead is an equivalent mutant (the
frame start, 340 dots on, catches the PPU up before the next rising edge), noted
and not counted.

**On the Linux machine (2026-11-28, turbo `e9ba680`, `--jobs 6`, load 45-68).**
References as in observable-contract.md (famicom-python `b5dbd2f`; nes-test-roms
`95d8f62`). The ten cases added for step 2 (the nine nes-test-roms ROMs and
`turbo-probes/turbo-cnrom-split`) got their reference traces from
`PYPY_GC_NURSERY=1M FAMICOM_REFERENCE=<famicom-python b5dbd2f checkout> python3
scripts/lockstep.py --cases scripts/cases-turbo.tsv --only
'other/|ppu_read_buffer|MMC1_A12|240pee|turbo-probes' --jobs 6 --reference-cache
external/refcache-turbo`, which judged step 2's own `famicom-trace` too: 10 of 10
identical on the full trace. Then, each table against its cache
(`target/release/famicom-lockstep --cases T --cache C --observable`):

| Table | Cache | Count |
| --- | --- | --- |
| `scripts/cases.tsv` (NROM test ROMs: catch-up on) | `refcache` | 200 of 200 |
| `scripts/cases-probes.tsv` | `refcache-probes` | 2 of 2 |
| `external/cases-rung5.tsv` | `refcache-mappers` | 581 of 581; the passive boards' dumps (mappers 0, 1, 2, 3, 7, 105, 155, 374, 470, 517) 29 of 29 |
| `external/cases-fds.tsv` | `refcache-mappers` | 6 of 6 |
| `external/cases-lagrange.tsv` | `refcache-mappers` | 1 of 1 |
| `scripts/cases-5b.tsv` | `refcache-5b` | 9 of 9 |
| `scripts/cases-559.tsv` | `refcache-559` | 2 of 2 |
| `scripts/cases-fds-auto.tsv` | `refcache-mappers` | 3 of 3 |
| `scripts/cases-machines.tsv` | `refcache` | 33 of 33 |
| `scripts/cases-peripherals.tsv` | `refcache-devices` | 54 of 54 |
| `scripts/cases-host.tsv` | `refcache-host` | 36 of 36 |
| `scripts/cases-vs.tsv` | `refcache-vs` | 66 of 66 |
| `scripts/cases-pc10.tsv` | `refcache-pc10` | 61 of 61 |
| `scripts/cases-turbo.tsv` | `refcache-turbo` | 80 of 80 |

Also there: `scripts/turbo-gate.sh` 80 of 80; `scripts/turbo-states.sh` 71 of 71 (the
table's distinct ROMs) and Super Tilt Bro 1 of 1; `scripts/turbo_seeded_faults.py`
9 of 9 as expected, the same counts as the gaming PC's. Logs:
`external/observable/step2/`.

### Multi-core and APU catch-up (2026-11-28 night, local)

The design is docs/multicore-design.md. Built on the gaming PC, gated there; sent to
the Linux machine as `turbo-multicore.bundle` (to `c0667c8`).

| Step | Commits | Gate here |
| --- | --- | --- |
| The board keeps the PPU's `nmi` and `frame` | `dcce516` | 80 of 80; 71 of 71 states |
| The PPU's fetches through a CHR view | `c106adf` | 80 of 80; 72 of 72 states; fault `chr-view-stale` caught |
| The PPU on a second core (feature `threads`, a prototype: data-race free by protocol, not yet sound under Rust's aliasing rules, see the design note) | `dea11fa`, `9df0c54`, `1b13410` | worker on: 80 of 80 three times, the NROM table 199 of 200 (AccuracyCoin's ROM not here); faults `thread-join-no-wait`, `thread-dma-unjoined`, `thread-publish-ahead` caught; Azahar: the worker ran on core 2, the threaded trace identical |
| APU catch-up (quiet clocks counted, run later in order) | `8e85dcb` | 80 of 80; 72 of 72 states; faults `apu-quiet-dmc`, `apu-quiet-long`, `apu-no-flush-write` (`apu-no-flush-4015` turned out an equivalent mutant) |

Wall clock on the desktop, 3000 frames, alternating: the worker on is x1.46 (Super
Tilt Bro, 1,597 against 1,095 frames/s) and x1.48 (quantum_disco_brothers, 1,823
against 1,230), the same checks. Not yet timed on the 3DS.

**On the Linux machine (2026-11-28, turbo `28ec34b`, `--jobs 4`, load 27-78).** The
references, caches and commands as step 2's Linux run (`external/observable/apu-*`;
`turbo-multicore` `c0667c8` was gated the same way first, 1,134 of 1,134 both ways).

| Gate | Count |
| --- | --- |
| Default build, the 13 tables and `cases-turbo.tsv`, `--observable` | 1,134 of 1,134 (rung 5 581, its passive boards' dumps 29) |
| Worker on (`--features threads`, `FAMICOM_TURBO_THREADS=1`), the same tables | 1,134 of 1,134 |
| The APU-heavy test ROMs among them (`dmc_dma_during_read4` 5, `sprdma_and_dmc_dma` 2, `cpu_interrupts_v2` 5, `apu_test` 8, `apu_reset` 6, `blargg_apu_2005.07.30` 11, `apu_mixer` 5, `dmc_tests` 4, `pal_apu_tests` 16) | 62 of 62, both builds |
| Rung 5's dumps seen writing $4010-$4013, or $4015 with the DMC bit, in frame 200, 450 or 599 (a scan of `famicom-trace --detail`; `apu-default/dmc-carts.txt`) | 53 of 53, both builds |
| `scripts/turbo-gate.sh`; `scripts/turbo-states.sh` | 80 of 80; 71 of 71 and Super Tilt Bro 1 of 1 |
| `scripts/turbo_seeded_faults.py` | 17 of 17 as expected: `apu-quiet-dmc` 5 of 80, `apu-quiet-long` 14, `apu-no-flush-write` 54; `catchup-no-bank-sync` 1 (`--only`, below) |

On this branch the script's `catchup-no-bank-sync` entry includes the `self.ppu.run_to(t);`
line after the condition (8e85dcb), so its text occurs once in `src/board.rs`. The faults
were run one at a time with `--only`; `catchup-no-bank-sync` through the script itself:
caught by 1 of 80 (`turbo-probes/turbo-cnrom-split`, `pic` on slice 3). `thread-dma-unjoined` was caught by
14 cases on `c0667c8` and 13 here: a threaded fault's count can move with timing.

### The board's per-cycle overhead and the 3DS's own shares (local)

`50b99d0`: a board with no IRQ source (`irq_never`) is not asked for its IRQ line
every cycle. `8434cce`: a passive board's ROM reads come from a copy of its PRG ROM
(`prg_rom_pages`), the pages refreshed after writes to the cartridge (seeded fault
`prg-stale-pages`, caught). Desktop: +2.4% and within noise; New 3DS: 18.36 to
18.59 frames/s together (+1.3%), the trace identical.

The 3DS has no profiler; feature `ablation` (measurement only) leaves a part's work
out, and the time saved is its share. Super Tilt Bro (PAL, 50 Hz), 600 frames, New
3DS, turbo `8434cce` plus the ablation fix `f2e2b7f`:

| Run | Frames/s | Share of the time |
| --- | ---: | --- |
| Exact (check 25C63A23, trace identical) | 18.59 (0.372x real time) | |
| Without the APU | 22.98 | APU about 19% |
| Without composing and drawing pixels | 20.20 | pixels about 8% |
| Without both | 25.44 (0.51x) | together about 27% |

The desktop's shares are close (APU 22%, pixels 7%), so its profile is a fair guide
to the ARM11's for this board. Most of the time (about 73%) is the CPU, the bus and
the board per cycle, and the PPU's fetches, sprite evaluation and scrolling.

### Step 3a: the pixel dots as a span (`31fe819`, `be3636c`, local)

`pixel_span` runs a visible line's pixel dots (2-256) in one loop, the readiness
tests made once and `set_pixel`'s records of the last two pixels written at the
end; and the pixel dot now runs on PAL's visible lines (the fork refused every
dot of a machine with an OAM refresh, so every PAL dot took the general path).

| Step | Count (gaming PC, turbo `be3636c`, oracle `be989fb`) |
| --- | --- |
| `scripts/turbo-gate.sh` | 80 of 80 observably identical |
| `scripts/turbo-states.sh` | 72 of 72 equal and interchangeable |
| Speed, WSL, 3000 frames, 5 alternating rounds, median | Super Tilt Bro (PAL): 1,024 frames/s against famicom-rust-fast's 626, x1.63 (step 2 alone x1.27); quantum_disco_brothers (NTSC, CNROM): 1,174 against 762, x1.54; the same check every round |
| Speed, New 3DS (804 MHz + L2) | Super Tilt Bro (PAL, 50 Hz), 600 frames: 18.36 frames/s, 0.367x real time, against famicom-rust-fast's 11.66: x1.57 (step 2 x1.21); check 25C63A23 and the per-frame trace identical to the desktop's |

**On the Linux machine (2026-11-28, turbo `b73d431`: step 3a with `irq_never` and the
PRG copy, `--jobs 4`, load 65-77).** The same references, caches and commands as
step 2's run above (`external/observable/step3a/`):

| Table | Count |
| --- | --- |
| `cases.tsv` | 200 of 200 |
| `cases-probes.tsv` | 2 of 2 |
| `cases-rung5.tsv` | 581 of 581; the passive boards' dumps 29 of 29 |
| `cases-fds.tsv`, `cases-lagrange.tsv`, `cases-5b.tsv`, `cases-559.tsv`, `cases-fds-auto.tsv` | 6, 1, 9, 2, 3 of as many |
| `cases-machines.tsv` | 33 of 33 (its 22 PAL and Dendy rows among them) |
| `cases-peripherals.tsv`, `cases-host.tsv` | 54 of 54, 36 of 36 |
| `cases-vs.tsv`, `cases-pc10.tsv` | 66 of 66, 61 of 61 |
| `cases-turbo.tsv` | 80 of 80 |

1,134 of 1,134 observably identical; the cases run as PAL or Dendy
(`--machine pal|dendy`), 42 in all (machines 22, peripherals 7, host 6, turbo 6, 559
1), all among them. `scripts/turbo-gate.sh` 80 of 80; `scripts/turbo-states.sh` 71 of
71 and Super Tilt Bro 1 of 1; `scripts/turbo_seeded_faults.py` 10 of 10 as expected
(`prg-stale-pages` caught by 2 of 80, first `240pee`). `cargo build --release
--features ablation` builds.

### Multi-core prototype on the Linux machine (turbo `c0667c8`, 2026-11-28, local)

docs/multicore-design.md describes it. `--jobs 4`, load 45-78; the references, caches and
commands as step 2's Linux run (`external/observable/mc-*`).

| Gate | Count |
| --- | --- |
| Default build, the 13 tables and `cases-turbo.tsv`, `--observable` | 1,134 of 1,134 (rung 5 581, its passive boards' dumps 29) |
| Worker on (`famicom-trace` built `--features threads`, `FAMICOM_TURBO_THREADS=1`, two threads per trace process seen), the same tables | 1,134 of 1,134 (rung 5 581, passive 29) |
| Worker on, the passive dumps and `cases-turbo.tsv` again, twice | 29 of 29 and 80 of 80, both times |
| `scripts/turbo-gate.sh` (default build) | 80 of 80 |
| `scripts/turbo-states.sh` (default build) | 71 of 71; Super Tilt Bro 1 of 1 |
| `scripts/turbo_seeded_faults.py` | 14 of 14 as expected, one of them by hand (below) |

The script stopped at `catchup-no-bank-sync`: its text `if ppu_register || address >= 0x8000 {`
now occurs twice in `src/board.rs` (`ppu_join()` sits under the same condition), so it
refuses to choose. The fault was applied by hand to the second, the catch-up before a
cartridge write, and judged the same way: caught, 1 of 80 (`turbo-probes/turbo-cnrom-split`,
`pic` differs on slice 3). The script's text needs the surrounding comment to be unique (fixed in `8e85dcb`: the
entry now includes the `self.ppu.run_to(t);` line that follows, which only the catch-up
site has).
The other 13 ran through the script (`--only` each): `chr-view-stale` 1 of 80 (the probe),
`thread-join-no-wait` 65, `thread-dma-unjoined` 14, `thread-publish-ahead` 65, the rest
as at step 3a.

Not tried: ThreadSanitizer. The installed nightly (1.78, 2024-02) cannot build this lock file
with `-Zbuild-std` (it fails to fetch `hashbrown 0.17`); a current nightly would be needed.
Equality on the observables says the worker's results match; it says nothing about the
aliasing the design notes as unsound.

**On the New 3DS (2026-11-28, turbo `28ec34b`: the PPU worker and APU catch-up; 804 MHz
and the L2).** Super Tilt Bro (PAL), 600 frames: one thread 18.78 frames/s (0.375x real
time; before APU catch-up 18.59), the PPU worker on core 2 26.62 frames/s (0.532x), x1.42.
Check 25C63A23 both ways, and the threaded per-frame trace is byte-identical to the
desktop's. Against famicom-rust-fast's 11.66 that is x2.28. APU catch-up barely moved one
thread on the device (x1.01, against x1.11 on the desktop).

**The PPU's batching on the New 3DS (2026-11-28, turbo `14b18dc`).** Super Tilt Bro
(PAL), 600 frames: one thread 23.76 frames/s (0.475x real time; x1.25 over `28ec34b`'s
18.99), the PPU worker on core 2 35.51 frames/s (0.710x; x1.35 over 26.35). Check
25C63A23 both ways, and the threaded trace is byte-identical to the desktop's. Against
famicom-rust-fast's 11.66 that is x3.05. With `wait-stats`, in a run of 16,897 ms the
CPU thread waited 1,387 ms (8%) and the worker was busy 9,800 ms (58%), so the CPU
thread's own work (about 15.5 s) is now the bound. Real time is 12 s for these 600
frames.

Desktop (WSL, 3,000 frames, 3 rounds, against `a57d6e4`): Super Tilt Bro about 1,050 to
1,350 frames/s on one thread and 1,375 to 1,880 threaded; quantum_disco_brothers 1,200
to 1,555 and 1,575 to 2,180. The same checks. Gate 81 of 81 (with the new
`turbo-oam-read-late` probe); states 71 of 71; the step's faults `tile-attr-next` (2
of 81), `tile-pattern-swap` (8), `eval-done-unstepped` (1, the probe) and
`sprite0-right-edge` (2, now through the shared `sprite_mix`) caught.

**The PPU's batching on the Linux machine (2026-11-28, turbo `ece3e8c`, `--jobs 4`, load
7-30).** References, caches and commands as before (`external/observable/ppub-*`). The new
probe's reference trace (`turbo-probes/turbo-oam-read-late`) was made by famicom-python
`b5dbd2f` through `scripts/lockstep.py --reference-cache external/refcache-turbo`: 1 of 1
identical on the full trace.

| Gate | Count |
| --- | --- |
| Default build, the 13 tables and `cases-turbo.tsv`, `--observable` | 1,135 of 1,135 (turbo 81, rung 5 581); the passive boards' dumps 29 of 29 |
| Worker on (`--features threads`, `FAMICOM_TURBO_THREADS=1`), the same | 1,135 of 1,135; passive 29 of 29 |
| `scripts/turbo-gate.sh`; `scripts/turbo-states.sh` | 81 of 81; 72 of 72 (the new probe's ROM among them) and Super Tilt Bro 1 of 1 |
| `scripts/turbo_seeded_faults.py` | 20 of 20 as expected, two of them by hand (below) |

The script, run whole, stopped at `thread-join-no-wait`: "the text to change occurs 2 times
in src/worker.rs" (`a57d6e4` copied the join loop into the `wait-stats` path). Run alone
(`--only`), `thread-dma-unjoined` is refused too: "the text to change occurs 0 times in
src/board.rs" (its `self.ppu_join();` is now `self.ppu_join(7);`). Both were applied by hand
(the threads build's own loop under `#[cfg(not(feature = "wait-stats"))]`; the OAM DMA's
`self.ppu_join(7);` removed) and judged the same way, worker on: caught by 66 and by 9 of
81. The rest ran through the script, one each with `--only`. The step's own:
`tile-attr-next` 2 (`test_ppu_read_buffer`, `240pee`); `tile-pattern-swap` 8
(`deadline_console_invitro`, `TANESPOT`, `quantum_disco_brothers`, `test_ppu_read_buffer`,
`mmc1_a12`, `240pee`, `PCM.demo.wgraphics`, `turbo-cnrom-split`); `eval-done-unstepped` 1,
`turbo-oam-read-late` only (its `bus` differs on slice 2). Each first difference is in `pic`,
except `eval-done-unstepped`'s, in `bus`.

`wait-stats` (desktop, Super Tilt Bro, 3,000 frames, worker on): 2,085 ms, 1,438.5 frames/s,
check E829E67D; the CPU thread waited 632 ms in 70,973 of 1,121,161 joins (event due 578 ms
in 5,811, cartridge write 53 ms in 11,549, every other site 0 ms), the worker busy 1,506 ms.

**Steps 5 and 6 on the New 3DS (2026-11-28, turbo `6f671f9`).** Super Tilt Bro (PAL),
600 frames, check 25C63A23 in every run and the threaded trace byte-identical to the
desktop's:

| Build | One thread | PPU worker on core 2 |
| --- | ---: | ---: |
| `14b18dc`, the PPU's batching | 23.76 | 35.51 (0.710x) |
| `78017ec`, the plain bus path | 27.80 | 37.32 (0.746x) |
| the same, no wait-stats timers | 28.06 | 38.20 (0.764x) |
| `2d6162b`, the quiet APU in closed form, plain tiles | 27.22 | 38.28 |
| `6f671f9`, `quiet_free` without a 64-bit division | 28.68 | 40.50 (0.810x) |
| `c420d3a`, a visible line's dots 257-340 as one span | 31.20 | 44.40 (0.888x) |
| `52c7e37`, the APU's quiet clocks shared with the worker (it takes them only with the PPU at its target; the CPU thread takes the rest, also while it waits) | 32.36 | **50.21 (1.004x)** |

**Real time, exact (2026-11-28).** Super Tilt Bro (PAL, 50 Hz) on the New 3DS, 600 frames
in 11.950 s with the PPU worker on core 2: 1.004x real time, check 25C63A23, the per-frame
trace byte-identical to the desktop's (and so to famicom-rust-fast's observables, which
the gate holds the desktop to). x4.31 over famicom-rust-fast's 11.66 frames/s on the same
device. The bench hashes every picture and the samples, work a frontend does not do; it
has no display or sound output, which a frontend adds. One game so far; the threading is
the prototype (docs/multicore-design.md, soundness). Along the way (with `wait-stats`):
the worker taking APU clocks after every PPU chunk left the PPU about 41,000 dots behind
at vblank (44.58 frames/s); taking them only when the PPU is at its target halved that
(47.32).

The ARM11 divides in software: with the closed form's division per stretch, switching it
off ran faster (28.55 against 27.02); with the division only when a stretch reaches a
sample, the closed form gains (28.68 against 28.39), and plain tiles gain 5% (against
27.24 without). The switches (`ablation`, measuring only) leave the output exact. Against
famicom-rust-fast's 11.66, threaded is x3.47. Desktop (WSL): Super Tilt Bro about 1,660
frames/s one thread and 2,060 threaded. Gate 81 of 81, states 72 of 72, the steps'
faults `plain-ignores-due` (66 of 81), `plain-no-phase` (28), `apu-skip-past-triangle`
(3), `apu-skip-parity` (3) and `tile-plain-transparent` (2) caught; `plain-ignores-dmc`
was an equivalent mutant (no quiet window while the DMC is active) and was replaced.

**Steps 5 and 6 on the Linux machine (2026-11-28, turbo `7796952`, `--jobs 4`).**
References, caches and commands as before (`external/observable/s56-*`); no new case, so no
new reference trace.

| Gate | Default build | Worker on |
| --- | --- | --- |
| The 13 tables and `cases-turbo.tsv`, `--observable` | 1,135 of 1,135 | 1,135 of 1,135 |
| Rung 5's passive boards' dumps | 29 of 29 | 29 of 29 |
| The APU-heavy test ROMs (`dmc_dma_during_read4` 5, `sprdma_and_dmc_dma` 2, `cpu_interrupts_v2` 5, `apu_test` 8, `apu_reset` 6, `blargg_apu_2005.07.30` 11, `apu_mixer` 5, `dmc_tests` 4, `pal_apu_tests` 16) | 62 of 62 | 62 of 62 |
| Rung 5's DMC-using dumps (`apu-default/dmc-carts.txt`) | 53 of 53 | 53 of 53 |
| `scripts/turbo-gate.sh`; `scripts/turbo-states.sh` | 81 of 81; 72 of 72 and Super Tilt Bro 1 of 1 | |
| `scripts/turbo_seeded_faults.py`, run whole | 25 of 25 as expected (24 caught, the internal change passes) | |
| `NO_APU_SKIP`, `NO_TILE_PLAIN` each on (`--features ablation`, set at the top of a scratch `famicom-trace`), `cases-turbo.tsv` against the oracle | 81 of 81 each | |

Every fault's text occurs exactly once in this tree, and the script ran all 25 without a
refusal. The new faults and every case that catches each (the first difference):
`plain-ignores-due` 66 (`bus`, with the CPU's registers); `plain-no-phase` 28 (`bus` and
`cyc`, the sprite-hit and overflow tests, `nmi_sync`, `scanline`, the demos);
`apu-skip-past-triangle` 3 and `apu-skip-parity` 3, the same three demos (TANESPOT,
quantum_disco_brothers, deadline_console_invitro), `snd` only; `tile-plain-transparent` 2
(TANESPOT slice 1,185, `test_ppu_read_buffer` slice 46), `pic` only. **Thin spot:** no test
ROM catches either closed-form APU fault; only three demos' sound does. Lists:
`s56-default/new-faults-cases.log`.

**Games from the user's library on the New 3DS (2026-11-28).** 600 frames each with
the bench's start-mash input; each check equals the desktop build's on the same file,
and each game is observably identical to famicom-rust-fast over those 600 frames on the
desktop (famicom-lockstep --observable, one thread and threaded):

| Build | Super Mario Bros. (NROM), one thread / threaded | Super Mario Bros. 3 (MMC3), one thread |
| --- | ---: | ---: |
| `5b29353` | 35.34 / 53.43 (0.889x) | 10.16 (0.169x, per-dot) |
| `5b29353` on 6502-rust-fast | 35.52 / 54.03 | 10.32 |
| `8173c5c`, MMC3 catch-up | 35.27 / 53.32 | 18.22 (0.303x) |
| `f247f43`, the worker for MMC3, on 6502-rust-fast | 35.49 / 53.59 (0.892x) | 18.57; threaded 25.21 (0.419x) |
| `17d9438`, the tile path for MMC3 (the address latches at their dots) | 35.48 / 53.44 | 21.56; threaded 30.04 (0.500x) |
| `c51022e`, MMC3's PRG pages (the plain read path), the board's copy of its IRQ line | 35.39 / 53.67 (0.893x) | 25.90; threaded **33.98 (0.565x)** |

Checks: SMB 0A45E4E8, SMB3 D2A60AA9, every run. 6502-rust-fast's A/B (same turbo
commit, same device): +0.5% to +1.6% on every row, so the core is a small share of
the CPU thread and the board's bus code the larger one (as the Linux machine's x86
profile said); turbo pins it from `b9821fe`. MMC3 has no worker yet (its fetches touch
the cartridge's A12 state) and no tile path (the cartridge must see each A12 change).

**Steps 7 and 8 on the Linux machine (2026-11-28, turbo `5b29353`, `--jobs 4`).**
References, caches and commands as before (`external/observable/s78-*`). The new probe's
reference trace (`turbo-probes/turbo-apu-quiet`) was made by famicom-python `b5dbd2f`
through `scripts/lockstep.py --reference-cache external/refcache-turbo`: 1 of 1 identical on
the full trace.

| Gate | Default build | Worker on |
| --- | --- | --- |
| The 13 tables and `cases-turbo.tsv`, `--observable` | 1,136 of 1,136 (turbo 82) | 1,136 of 1,136 |
| Rung 5's passive boards' dumps | 29 of 29 | 29 of 29 |
| The APU-heavy test ROMs (the 62 of the APU gate, as their own table) | 62 of 62 | 62 of 62, three runs |
| Rung 5's DMC-using dumps (53, as their own table) | 53 of 53 | 53 of 53, three runs |
| `cases-turbo.tsv` | 82 of 82 | 82 of 82, three runs |
| `scripts/turbo-gate.sh`; `scripts/turbo-states.sh` | 82 of 82; 73 of 73 (the probe's ROM among them) and Super Tilt Bro 1 of 1 | |
| `scripts/turbo_seeded_faults.py`, run whole | 27 of 27 as expected, no refusal | |

No worker-on run differed from another. The faults with the probe: `apu-skip-past-triangle`
and `apu-skip-parity` caught by 4 each (deadline_console_invitro, quantum_disco_brothers,
TANESPOT, `turbo-apu-quiet`), so a test ROM now catches the closed form.
`sprite-span-no-time` 80 of 82. `thread-apu-unfinished`: the script printed "88 of 105
cases differ" because it counts lines; 21 of the faulted traces crashed with glibc's
"realloc(): invalid old size", whose message spans lines. Counted by case it is 64 of 82:
43 differ, 21 crash (the fault lets both threads run the APU at once), 18 identical. Lists:
`s78-default/new-faults-cases.log`, raw output `s78-default/*.raw.log`.

**MMC3 catch-up on the Linux machine (2026-11-28, turbo `4f092a8`, on 6502-rust-fast
`c89a11a` by git; the oracle famicom-rust-fast `be989fb` on 6502-rust; `--jobs 4`).**
References, caches and commands as before (`external/observable/mmc3-*`).

| Gate | Default build | Worker on |
| --- | --- | --- |
| The 13 tables and `cases-turbo.tsv`, `--observable` | 1,136 of 1,136 | 1,136 of 1,136 |
| Rung 5's passive boards' dumps | 29 of 29 | 29 of 29 |
| Rung 5's MMC3-family dumps (`external/cases-mmc3-rung5.tsv`, 136) | 136 of 136 | 136 of 136, three runs |
| of them `Mmc3Board`, deferrable (mapper 4 but submappers 1 and 3: 4.0, 4.2, 4.4, 4.5, 4.6) | 8 of 8 | 8 of 8, three runs |
| of them the rest (4.1 MMC6, 4.3 MC-ACC, and 37, 45, 47, 48, 52, 64, 74, 114-116, 118, 119, 121, 123, 134, 158, 165, 176, 187, 189, 191, 192, 194-199, 205, 208, 215, 219, 238, 245, 249, 250, 254, 258, 260, 262, 263, 268, 292, 313, 334, 399, 406, 412, 422, 451, 512, 513, 516, 523, 534, 540, 555, 594, 12, 14) | 128 of 128 | 128 of 128, three runs |
| The 12 MMC3 IRQ tests of `cases-turbo.tsv` (mapper 4, deferrable) | 12 of 12 | 12 of 12, three runs |
| The APU-heavy 62; rung 5's DMC-using 53 | 62 of 62; 53 of 53 | 62 of 62; 53 of 53 |
| `scripts/turbo-gate.sh`; `scripts/turbo-states.sh` | 82 of 82; 73 of 73 and Super Tilt Bro 1 of 1 | |
| `scripts/turbo_seeded_faults.py`, run whole | 29 of 29 as expected, no refusal | |

"MMC3 family" is every mapper whose cartridge holds the MMC3 core (`Mmc3` or `Mmc3Board`), as
the cartridge sources build them; 44 and 49 are not in rung 5's table. The script's counts
now agree with a count by case name: `thread-apu-unfinished` 77 of 82 (20 of the 77
crashed: the fault lets both threads run the APU), `internal-status-bit` 0 of 82. The new
faults: `mmc3-irq-unbounded` and `mmc3-irq-unbounded-threads` caught by 2 each,
`mmc3_test_2/4-scanline_timing` and `mmc3_irq_tests/4.Scanline_timing`. With the MMC3
cases now on catch-up, the scheduler's faults are caught more widely (`catchup-due-late`,
`thread-join-no-wait`, `thread-publish-ahead` 79 of 82, from 67).

**The MMC3 tile path, PRG pages, idle JMP and filter-ahead on the Linux machine (2026-11-29,
turbo `e951f72`, `--jobs 4`).** References, caches and commands as before
(`external/observable/smb-*`); the oracle famicom-rust-fast `be989fb`.

| Gate | Default build | Worker on (three runs) |
| --- | --- | --- |
| The 13 tables and `cases-turbo.tsv`, `--observable` | 1,136 of 1,136 | 1,136 of 1,136 each |
| Rung 5's passive boards' dumps | 29 of 29 | 29 of 29 each |
| The APU-heavy 62; rung 5's DMC-using 53 | 62; 53 | 62; 53 each |
| MMC3: rung 5's family 136 (deferrable 8, the rest 128); the IRQ tests 12 | 136 (8, 128); 12 | the same each |
| MMC3 games (`external/cases-mmc3-games.tsv`, 8 retail IRQ-split games, `external/cases-mmc3-games.md`) | 8 of 8 | 8 of 8 each |
| Idle loops (`external/cases-idle.tsv`: a frame-IRQ probe, Super Mario Bros. NTSC and PAL; `external/cases-idle.md`) | 3 of 3 | 3 of 3 each |
| `scripts/turbo-gate.sh`; `scripts/turbo-states.sh` | 82 of 82; 73 of 73 and Super Tilt Bro 1 of 1 | |
| `scripts/turbo_seeded_faults.py`, run whole | 36 of 36 as expected, no refusal | |

The new faults on `cases-turbo.tsv`: `cart-irq-copy-stale` 6, `idle-past-due` 6,
`idle-past-quiet` 1 (deadline_console_invitro), `idle-no-phase` 2, `idle-frame-unchecked` 3,
`idle-apu-twice-threads` 5, `filter-ahead-history-threads` 65. Applied by hand against the
games, `cart-irq-copy-stale` is caught by none of the 8. `idle-past-quiet` against the idle
table: 3 of 3 (the probe on slice 3 in `bus`, the frame IRQ taken late; both Super Mario
Bros. in `snd`).

**ThreadSanitizer, on the gaming PC's WSL (2026-11-28, turbo `8174749`).** `famicom-bench`
built with `RUSTFLAGS=-Zsanitizer=thread`, `-Zbuild-std`, nightly, `--features threads`,
run with `FAMICOM_TURBO_THREADS=1` (the `ppu` thread seen running, 2.1 s of CPU in a 3,000-frame
run): Super Tilt Bro 300 and 3,000 frames, quantum_disco_brothers 1,500 frames,
`turbo-cnrom-split` 600 frames. No ThreadSanitizer reports in any of them, and each check
matches the single-threaded build's (F169E445 at 300 frames, 4C852177, C6320E4E). That is
evidence that no data race happens at the machine level on these runs. ThreadSanitizer
does not check Rust's aliasing rules, so the gap above stands. Miri would report it, and it
has not been run.

### Step 1: the gate

| Step | Command | Count |
| --- | --- | --- |
| The observable filter's unit test | `cargo test --release --bin famicom-lockstep` | 1 of 1 |
| The targeted cases (70 then) | `scripts/turbo-gate.sh` | 70 of 70 (turbo `9179ae9`, oracle `be989fb`; first at `63997c3`) |
| Seeded faults | `scripts/turbo_seeded_faults.py` | 6 of 6 (at `63997c3`) |
| Save states | `scripts/turbo-states.sh` | 62 of 62 (turbo `c28d937`, oracle `be989fb`) |
| The ladder's 13 tables and turbo's, against the reference's caches, `--observable` | on the Linux machine (observable-contract.md) | 1,124 of 1,124 (turbo `c28d937`, 2026-11-28) |

## MMC3's IRQ seen late: two faults in the bound (2026-12-23)

Turbo runs the PPU late and catches it up when MMC3's IRQ could next come. Twice the time it
reckoned was too late, so the IRQ was seen late, up to a line in the probes:

- **`8f582bf`** (2026-11-29, the public main when this was written): the bound was reckoned
  before the cartridge took a write at $8000-$FFFF, so a latch, reload or enable in
  mid-screen left the time from before. Fixed in `d6d9d6d`.
- **`d6d9d6d` to `45598f3`** (never the head of the public main): `Ppu::a12_rise_bound`
  took an 8x8 sprite fetch window as spent after its dot 261, though A12 may have been
  low until then ($2000 moving the sprites to $1000, or $2001 turning rendering on, inside dots 261-319). Fixed in `e17dc49`.

The targeted cases did not show either (those of `d6d9d6d` were 84 of 84 with the second fault in): test
ROMs, games and probes write these registers where a programmer would. So the ladder has a rung of 60 random MMC3 programs, writes at any dot, against the
oracle (`scripts/make_mmc3_random.py`). With the two probes of `e17dc49`:

| Tree | Observably identical, of 62 |
| --- | ---: |
| `8f582bf` | 9 |
| `45598f3` | 29 |
| `e17dc49` | 62 |

Real games: none known to show it. `8f582bf` is observably identical to the reference on eight
commercial games that split the screen with this IRQ (*Super Mario Bros. 3*, *Kirby's Adventure*, *Mega
Man 3* to *6* and others, 1,800 frames each) and on the 136 MMC3 and clone dumps of rung 5 (600 frames
each). That is what was run; a game that sets the IRQ up in mid-screen could still show it.

Not covered by any rung: these programs with `--features threads`; the clones built on MMC3 with writes
at random dots (the programs are mapper 4.0); save states taken inside such a window.

### Steps 17 to 32: what the New 3DS showed (2026-12-24, branch `speed-2026-12-24`, local)

Each step was timed on the console within minutes of its build (TurnAround), so each is here for
what it does there. The three that mattered most were not where the profile of the desktop pointed:
the APU, and two places that waited or went dot by dot for nothing.

| Step | What | Why it is the same |
| --- | --- | --- |
| 17 | Any short loop that only reads RAM or PRG runs in bulk (`Board::idle_loop`) | a round that ends as it began, and wrote nothing, repeats until something outside the CPU is seen |
| 18 | A line's whole tiles in one loop (`Ppu::tiles_run`) | the shifters as three tiles in a row, one nibble a pixel; the conditions hold for the whole span |
| 19, 20 | 32-bit divisions for near times; an MMC3 A12 fall divides only the time since the last | the ARM11 divides in software, 64 bits dearest |
| 21 | Sprite slots 0-7 and the next line's first two tiles through the CHR view | as step 16's tiles: plain look-ups, A12's changes sent at their dots |
| 22 | The APU's quiet clocks from event to event; levels met before looked up (`Mixer`) | nothing else moves between a timer firing and a sample falling due; the level depends on four outputs |
| 23 | Quiet too while the DMC plays the bits it has | its next request is known to the clock |
| 24 | Waiting loops that read $2002 (`Ppu::status_steady_until`) | sprite 0 is hit no earlier than the line after the first one in its range; overflow needs a line with 8 sprites |
| 25 | A $2007 write with nothing drawn takes effect at once | nothing can look in the 5 dots between, nor does the run end in them |
| 26 | One time for all the questions of a plain cycle (`plain_until`); plain writes of RAM | what it is made from changes only in a cycle that is not plain |
| 27 | Catch-up for MMC2, MMC4, BNROM, GxROM, UN1ROM, UNROM 180, CPROM, Color Dreams, Camerica, Namco 108 | each read for it: only writes at $8000 up change what a fetch gives; the MMC2's latches are the fetches' own |
| 28, 29 | The MMC5 told the time of its fetches; then a view for whole tiles | its idle count, frame, scanline and IRQ follow from the fetches' times; accesses that show them wait for the PPU |
| 30 | Catch-up for VRC1, 2, 3, 4, 6, 7, FME-7, Sunsoft-3 and 4, G101, H3001, TAM-S1, SS88006, JF-16, JF-17, TC0190, Namco 175/340 | the PPU side is look-ups; the IRQ counter and the sound stay on every M2 |
| 31 | Those IRQ counters (not a sound chip that is heard) clocked late | the counter says when it will come |
| 32 | Whole tiles with the MMC3's background at $1000, and through the MMC2's view | a rise 4 dots after a fall is never counted; the view holds up to a tile $FD or $FE |

Not taken: boards that bank through registers below $8000 (Bandai's FCG, Taito's X1-005 and
X1-017, JF-11, JF-13, NINA-001), where the PPU is not brought up to date first; Namco 163.

**New 3DS, milliseconds a frame** (famicom-3ds `bench`, 900 frames with input, the PPU worker on; the
check of every picture and sample is the same in every column; repeats agree to about 1 %):

| Game | `32a3877` | 17 | 18, 19 | 20, 21 | 22 | 23 | 24 | 26 | Frames/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Super Mario Bros. | 13.21 | 13.39 | 11.51 | 10.69 | 10.16 | 9.98 | 8.28 | 7.49 | 76 to 134 |
| Super Mario Bros. 3 | 16.91 | 15.54 | 13.59 | 12.60 | 11.88 | 9.41 | 9.25 | 8.56 | 59 to 117 |
| Mega Man 2 | 17.89 | 14.35 | 12.60 | 12.09 | 8.73 | 8.71 | 8.53 | 8.08 | 56 to 124 |
| Kirby's Adventure | 19.12 | 19.41 | 18.11 | 17.36 | 16.65 | 10.04 | 9.82 | 8.71 | 52 to 115 |
| Gradius | 23.11 | 23.12 | 21.96 | 21.90 | 19.26 | 19.15 | 7.69 | 7.10 | 43 to 141 |
| Contra | 13.92 | 14.03 | 13.25 | 12.07 | 11.34 | 10.98 | 10.78 | 7.84 | 72 to 128 |

The builds after step 26 are 1 to 8 % slower on these six (more code; none of them uses it). On **one
thread** they go from 19.0, 27.7, 27.6, 29.9, 27.9 and 23.3 ms to 12.1, 13.0, 12.6, 14.5, 11.5 and 17.3
(`ef70fac`, step 24). Step 25 is for loading screens: in the player the longest frames of the six go from
29-38 ms to 18-21 (Kirby's first three frames apart). Castlevania III goes from 108 ms a frame to 24 with
step 28 and 14.6 with 29 in the player; Punch-Out!! from 89 to 15.

Wrong turns worth remembering. Step 17's first form was exact, passed every gate and never fired on loops
that end in a branch (the poll a taken branch leaves behind read as a pending request): it only cost time,
which the console showed and a count explained. Comparing every register on every short jump cost Contra
6 %; the program counter and one count first, under 1 %. Step 24's first form was wrong: vblank had begun
between the read and the decision; 81 of the 87 cases caught it. Step 25's too: a frame that begins inside
the writing instruction ends the run behind it, and a state saved there had the effect already; the tables
did not catch that, a comparison of registers and states at every frame did.

A review of `f643806` found two more, both mended in `61b5255`. A loop that polls $2002 in bulk could be
left by an IRQ at the end of the APU's quiet window with the latch's upper bits as old as the bulk was long
(a state that differs, and much later a read of $2000 that can). And the MMC5, run late, took a $2007 write
below $2000 for a read. The unit tests could not show the second: they compared with single steps, which run
a board late too. They compare with every cycle run as inherited now (`Board::every_cycle`).

Gate of `61b5255` on the gaming PC, 2026-12-24 (each table on one thread and on two, but the last three rows):

| Gate | Count |
| --- | --- |
| `turbo-gate.sh` | 87 of 87 |
| Games that wait; Super Mario Bros. and 3 played | 13 of 13; 2 of 2 |
| The 13 tables | 1,054 of 1,054 |
| `turbo-states.sh` | 78 of 78 equal and interchangeable |
| The ladder, AccuracyCoin in it | green; 147 of 147 |
| Seeded faults | 97 of 97 caught: 84 run on `f643806`, 6 on `9684c28`, 7 on `61b5255` |

Beside it, against `32a3877` on Windows: 76 games of 2,400 frames alike in every bus cycle, picture, sample,
register and state, and their states at 1,500 odd stops each, on one thread and two. Of the 94 faults first run
on `f643806` ten passed unseen: three sat in code the cases no longer reach and were moved, six had no program
that saw them and have a unit test each, and one is taken out: that nothing else is pending when a $2007 write
is settled at once is in the code, untested.

## Inherited from famicom-rust-fast

### The gate: `scripts/ladder.sh`

Measured on 2026-11-27 on the tree committed as the merge of famicom-rust `cef790d`
(branch `pc10-watchdog-states`: PlayChoice-10 save states taken while the watchdog
counts), `JOBS=6`, 1,436 s on a shared machine at load about 40
(`external/ladder-wd-states.log`). The tree under `src/` differs from `ced0fab`'s only
in the binary `famicom-pc10-states`.

| Step | Count |
| --- | --- |
| `cargo test --release` | all pass; `tests/playchoice.rs` 28, `tests/vs_system.rs` 32 |
| Rung 1, nestest | 8,991 lines, 0 differ |
| Rung 2, lockstep | 200 of 200; the probes 2 of 2 |
| Rung 5, lockstep | 581 of 581; the FDS 6; Lagrange Point 1; the 5B 9; 559 2; AutoDisk 3 |
| Rung 6, lockstep | machine rows 33; peripherals 54; host input 36; the Vs. System 66; the PlayChoice-10 61 (of as many; the watchdog case among them) |
| Rung 3, test ROM tables | 197 of 197 agree |
| Rung 4, AccuracyCoin | 147 of 147 on the reference's 126,984,584 CPU cycles and 4,264 frames |
| Save states | 363 of 363; the 5B and 559, 5 of 5; Vs. UniSystem 43 of 43; PlayChoice-10 cabinets 56 of 56; saved while the watchdog counts (our supervisor program, *Super Mario Bros.*, `--at` 40, 43, 49, 52) 4 of 4 |
| CI's checks | `cargo clippy --release --all-targets -- -D warnings` and `cargo fmt --check` clean with the stable toolchain (rustc 1.99.1) |

### Speed

`ced0fab` and the merge of `cef790d` change nothing on the cycle path (the tracers'
`--bios-program`, a unit test and the gate's scripts), so no A/B was run; the last one is the PlayChoice-10's merge:
`scripts/ab.sh eefb681` against `34ea83a`, 12 rounds of 300 frames on the five bench
games, best of each side, one pinned core:

| Layout | The plain carry | Kept: `Apu::clock` inlined, `idle_cycle` cold |
| --- | ---: | ---: |
| default | x1.002 | x1.006 |
| 32-byte blocks (`nf5`) | x0.989; again x0.985 (A/A x1.003) | x0.995 |
| 64-byte blocks (`nf6`) | x0.998 | x0.996 |

Logs: `external/ab-pc10.log`, `ab-pc10-nf5.log`, `ab-pc10-inline.log`.

### Seeded faults

`scripts/seeded_faults.py` (fresh timestamps, a target directory per fault), all 18,
2026-11-24:

| Set | Tree | Result | Log |
| --- | --- | --- | --- |
| The fork's six, the mask test, `apu-quiet-run-without-its-start` | `ce18b7e` | 8 caught: rung 2 (7), the RP2C03B probe (1) | `external/faults-rerun-ce18b7e.log` |
| The Vs. System's three | `ce18b7e` | 3 caught, the Vs. table (*Vs. Ice Climber*) | the same |
| The PlayChoice-10's eight | `ced0fab` | 8 caught, the PlayChoice-10 table; the watchdog's count and the latch's SDCS rule by `pc10-watchdog-Super_Mario_Bros` | `external/faults-pc10-ced0fab.log` |

The ten re-run on `ce18b7e` were first judged before the script's fresh-build fix;
their verdicts are unchanged. Before `ced0fab` two PlayChoice-10 faults escaped every
lockstep table (the watchdog on the seventh blank, caught only by `cargo test`; the
latch's SDCS rule, by nothing); none does now. The README, "Seeded faults", has the
detail.
