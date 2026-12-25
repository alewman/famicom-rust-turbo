#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Turbo's gate proves it can fail (charter; methodology: seeded faults).

Each fault is a one-line change of the kind a catch-up gets wrong: the PPU a dot
early or late where the CPU and the PPU touch (the $2002 race, the vblank flag,
sprite 0), MMC3's A12 filter, the DMC's DMA a cycle late. Each is applied in a
worktree of HEAD under external/ (the tree you work in is never touched), that
copy's famicom-trace is built, and scripts/turbo-gate.sh's comparison runs on the
whole case table. A fault is CAUGHT when a case differs.

One more is not a fault: a change to state nobody can see (a status bit no read
returns). It must PASS the observable gate (and would fail a full-trace one):
the room turbo is allowed.

A sixth field: "threads", judged with the worker on; "tests", judged by tests/waiting_loops.rs.

    python3 scripts/turbo_seeded_faults.py [--jobs N] [--only NAME]

NES_TEST_ROMS as famicom-lockstep takes it. Run scripts/turbo-gate.sh first: it
builds the oracle and this tree's famicom-lockstep.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXE = ".exe" if os.name == "nt" else ""

# (name, file, text, replacement, expected): expected "caught" or "passes".
FAULTS = [
    (
        "vbl-race-dot",
        "src/ppu.rs",
        "if self.line == self.timing.vblank_line && self.dot == 0 {",
        "if self.line == self.timing.vblank_line && self.dot == 1 {",
        "caught",
    ),
    (
        "vbl-set-late",
        "src/ppu.rs",
        "        if dot == 1 {\n            if line == self.timing.vblank_line {",
        "        if dot == 2 {\n            if line == self.timing.vblank_line {",
        "caught",
    ),
    # (Pixel 254 is drawn by the runs of whole tiles since step 18, pixel 255 by its dot.)
    (
        "sprite0-right-edge",
        "src/ppu.rs",
        "                        if bg != 0 && sprite & IS_SPRITE0 != 0 {\n",
        "                        if bg != 0 && sprite & IS_SPRITE0 != 0 && x0 + p != 254 {\n",
        "caught",
    ),
    (
        "sprite0-at-255",
        "src/ppu.rs",
        "if bg != 0 && sprite & IS_SPRITE0 != 0 && x != 255 {",
        "if bg != 0 && sprite & IS_SPRITE0 != 0 {",
        "caught",
    ),
    (
        "mmc3-a12-filter",
        "src/cartridge/mmc3.rs",
        "pub const A12_LOW_FALLS: i64 = 3;",
        "pub const A12_LOW_FALLS: i64 = 2;",
        "caught",
    ),
    (
        "dmc-dma-late",
        "src/board.rs",
        "if get && dmc_age.is_some_and(|age| age >= 2) {",
        "if get && dmc_age.is_some_and(|age| age >= 3) {",
        "caught",
    ),
    # The scheduler's own (step 2): a catch-up a few dots late, a bank write
    # the PPU is not caught up before, vblank's start not a time it is caught up
    # to (NMI seen late). (Dropping the vblank clear instead is an equivalent
    # mutant: the frame-start event, 340 dots on, catches the PPU up before any
    # next rising edge, and register accesses between catch it up anyway.)
    (
        "catchup-due-late",
        "src/ppu.rs",
        "due = due.min(self.time + (ahead - 3) * self.dot_ticks);",
        "due = due.min(self.time + (ahead + 3) * self.dot_ticks);",
        "caught",
    ),
    (
        "catchup-no-bank-sync",
        "src/board.rs",
        "        let sync = ppu_register || address >= 0x8000 || low;",
        "        let sync = ppu_register || low;",
        "caught",
    ),
    (
        "catchup-no-vbl-set",
        "src/ppu.rs",
        "            (self.timing.vblank_line, 1),\n            (self.prerender_line, 1),\n",
        "            (self.prerender_line, 1),\n",
        "caught",
    ),
    # The direct PRG read: the pages not refreshed after a write to the
    # cartridge (a bank switch read through the old page).
    (
        "prg-stale-pages",
        "src/board.rs",
        "        if address >= 0x4020 {\n            self.refresh_prg_pages();\n        }\n",
        "",
        "caught",
    ),
    # The CHR view (multi-core step 2): taken once per run, never retaken after a
    # bank or mirroring write.
    (
        "chr-view-stale",
        "src/board.rs",
        "        if self.catch_up {\n            self.ppu.chr_view = self.ppu.cart.chr_view();",
        "        if self.catch_up && self.ppu.chr_view.is_none() {\n            self.ppu.chr_view = self.ppu.cart.chr_view();",
        "caught",
    ),
    # The worker (feature `threads`, run with FAMICOM_TURBO_THREADS=1): a join that
    # does not wait, the DMA's OAM write touching the PPU unjoined (the bug the
    # first threaded gate found), a target published ahead of the CPU's time.
    (
        "thread-join-no-wait",
        "src/worker.rs",
        "#[cfg(not(feature = \"wait-stats\"))]\n        while self.shared.done.load(Ordering::Acquire) < target {",
        "#[cfg(not(feature = \"wait-stats\"))]\n        while false && self.shared.done.load(Ordering::Acquire) < target {",
        "caught",
        "threads",
    ),
    (
        "thread-dma-unjoined",
        "src/board.rs",
        "                self.ppu_join(7);\n                self.ppu.run_to(t + self.ppu_access);\n                self.ppu.oam_dma_write(value);",
        "                self.ppu.run_to(t + self.ppu_access);\n                self.ppu.oam_dma_write(value);",
        "caught",
        "threads",
    ),
    (
        "thread-publish-ahead",
        "src/board.rs",
        "worker.publish(t);",
        "worker.publish(t + 4096 * self.cycle_ticks);",
        "caught",
        "threads",
    ),
    # APU catch-up: quiet while the DMC still has bytes, a quiet window too
    # long (a frame-counter step inside it), $4015 read without the owed clocks.
    (
        "apu-quiet-dmc",
        "src/apu.rs",
        "        (end - next).min(self.dmc_quiet())\n    }",
        "        end - next\n    }",
        "caught",
    ),
    (
        "apu-quiet-long",
        "src/apu.rs",
        "        (end - next).min(self.dmc_quiet())\n    }",
        "        (end - next + 8).min(self.dmc_quiet())\n    }",
        "caught",
    ),
    # (A $4015 read without the owed clocks is an equivalent mutant: inside a
    # quiet window nothing it reports can change, and its frame-IRQ clear
    # commutes with the owed clocks. Noted, not counted.) A register write without
    # them is not: the owed clocks would run with the new values.
    (
        "apu-no-flush-write",
        "src/board.rs",
        "            self.apu_flush();\n            self.apu.write(address, value);",
        "            self.apu.write(address, value);",
        "caught",
    ),
    # The PPU's batching (step 4): a tile's pixels with the attribute fetched for
    # the next tile; a tile's pattern bytes swapped; the closed form after sprite
    # evaluation is done leaving the OAM address unstepped (seen by a $2004 read
    # during rendering, or by evaluation's end on the next sprite fetch's bus).
    (
        "tile-attr-next",
        "src/ppu.rs",
        "        let at = self.at_latch;\n        let fill = |set: bool|",
        "        let at = (self.at_byte >> (((self.v >> 4) & 4) | (self.v & 2))) & 3;\n        let fill = |set: bool|",
        "caught",
        "tests",
    ),
    (
        "tile-pattern-swap",
        "src/cartridge/banked.rs",
        "            return (nt, ciram[(page | attribute) & 0x7FF], lo, hi);",
        "            return (nt, ciram[(page | attribute) & 0x7FF], hi, lo);",
        "caught",
    ),
    (
        "eval-done-unstepped",
        "src/ppu.rs",
        "            self.oam_addr = ((a + 4 * (evens as u32 - 1)) & 0xFF) as u8;",
        "            self.oam_addr = ((a + 4 * (evens as u32 - 2)) & 0xFF) as u8;",
        "caught",
    ),
    # The CPU's bus (step 5): the plain read path taken with the PPU due (an NMI
    # or a vblank seen late), or not flipping the get/put phase (DMA's alignment).
    # (Taking it with a DMC DMA requested instead is an equivalent mutant: the
    # APU gives no quiet window while the DMC has a request or bytes left, so the
    # path's own dmc_request test is a guard.)
    (
        "plain-no-phase",
        "src/board.rs",
        "            self.apu_pending += 1;\n            self.put = !self.put;\n            let a = address as usize;",
        "            self.apu_pending += 1;\n            let a = address as usize;",
        "caught",
    ),
    # Step 6: the quiet APU's closed form running through the clock where the
    # triangle's timer fires, or not flipping the get/put phase over an odd
    # stretch; a plain tile's table giving a transparent pixel its attribute's
    # colour instead of the backdrop.
    (
        "apu-skip-past-triangle",
        "src/apu.rs",
        "        let mut tri_at = self.triangle.timer as u32 + 1;",
        "        let mut tri_at = self.triangle.timer as u32 + 2;",
        "caught",
    ),
    (
        "apu-skip-parity",
        "src/apu.rs",
        "        if n & 1 != 0 {\n            self.put = !self.put;\n        }",
        "        if n & 1 == 2 {\n            self.put = !self.put;\n        }",
        "caught",
    ),
    (
        "tile-plain-transparent",
        "src/ppu.rs",
        "            *entry = self.palette[if index & 3 == 0 { 0 } else { index }];",
        "            *entry = self.palette[index];",
        "caught",
    ),
    # Step 7: the span of a line's dots after the pixels not advancing the time
    # (its fetches and the sprite lanes' start times at the span's start).
    (
        "sprite-span-no-time",
        "src/ppu.rs",
        "            self.time += ticks;\n            self.dot = dot;\n            if dot == DOTS - 3 {",
        "            self.dot = dot;\n            if dot == DOTS - 3 {",
        "caught",
    ),
    # Step 8 (threads): the APU's flush not finishing the quiet clocks handed to
    # the worker before the CPU side touches the APU.
    (
        "thread-apu-unfinished",
        "src/board.rs",
        "                worker.finish_apu(&mut self.apu);",
        "",
        "caught",
        "threads",
    ),
    # Step 9: MMC3 catch-up with no bound on its IRQ (the PPU run late past the
    # A12 rise that raises it: the IRQ seen late).
    (
        "mmc3-irq-unbounded",
        "src/cartridge/mmc3.rs",
        "    fn irq_quiet_until(&self, now: i64) -> i64 {\n        let m = &self.m;\n        if m.irq || !m.irq_enabled {",
        "    fn irq_quiet_until(&self, now: i64) -> i64 {\n        let m = &self.m;\n        if true || m.irq || !m.irq_enabled {",
        "caught",
    ),
    # The same with the worker on: unbounded, the worker runs the fetch that
    # raises the IRQ, which the CPU side then reads late.
    (
        "mmc3-irq-unbounded-threads",
        "src/cartridge/mmc3.rs",
        "    fn irq_quiet_until(&self, now: i64) -> i64 {\n        let m = &self.m;\n        if m.irq || !m.irq_enabled {",
        "    fn irq_quiet_until(&self, now: i64) -> i64 {\n        let m = &self.m;\n        if true || m.irq || !m.irq_enabled {",
        "caught",
        "threads",
    ),
    # (Step 10, the tile path's address latches for a board that watches them: a
    # latch left out there is an equivalent mutant for the MMC3. Inside a tile A12
    # is low for at most 4 dots (the nametable and attribute fetches) and the
    # filter counts a rise only after three M2 falls low (about 9 dots), so no
    # in-tile change of A12 is counted; the rise each line counts comes in the
    # dots after 256, which stay on their own path. Not a fault the gate can see.)
    # Step 11: the board's copy of a deferrable board's IRQ line not taken again
    # after a write at $8000-$FFFF (MMC3: an acknowledge or enable not seen).
    (
        "cart-irq-copy-stale",
        "src/board.rs",
        "            self.refresh_chr_view();\n            if self.cart_due {\n                self.cart_irq_seen = self.ppu.cart.irq();",
        "            self.refresh_chr_view();\n            if self.cart_due {\n                let _ = self.ppu.cart.irq();",
        "caught",
    ),
    # Step 12, the idle JMP run in bulk: an iteration past the PPU's due time or
    # past the APU's quiet window, the get/put phase not flipped over an odd
    # count, the frame target not checked after the step (the run's stop missed),
    # and threaded, the APU clocks handed to the worker at a publish counted twice.
    (
        "idle-past-due",
        "src/board.rs",
        "        let last = self.apu_quiet_until.min(self.ppu_due - 1);",
        "        let last = self.apu_quiet_until.min(self.ppu_due + 2 * ct);",
        "caught",
    ),
    (
        "idle-past-quiet",
        "src/board.rs",
        "        let last = self.apu_quiet_until.min(self.ppu_due - 1);",
        "        let last = (self.apu_quiet_until + 3 * ct).min(self.ppu_due - 1);",
        "caught",
    ),
    (
        "idle-no-phase",
        "src/board.rs",
        "            // Three flips each: one net flip an iteration.\n            if n & 1 != 0 {",
        "            // Three flips each: one net flip an iteration.\n            if false {",
        "caught",
    ),
    (
        "idle-frame-unchecked",
        "src/system.rs",
        "        if self.cpu.pc == pc && self.cpu.bus.frame() < frame {",
        "        if self.cpu.pc == pc {",
        "caught",
    ),
    (
        "idle-apu-twice-threads",
        "src/board.rs",
        "                self.apu_pending -= 3;\n",
        "",
        "caught",
        "threads",
    ),
    # Any waiting loop's rounds in bulk (Board::idle_loop): a round that writes taken
    # for one that does not, a read of a register too, a round past the PPU's next event
    # or the APU's quiet window, the phase of an odd round, the registers not compared, and
    # threaded, the clocks handed to the worker at a publish counted twice.
    (
        "loop-write-unmarked",
        "src/board.rs",
        "        self.marks = self.marks.wrapping_add(1);\n        let t = self.begin_cycle(address, false);",
        "        let t = self.begin_cycle(address, false);",
        "caught",
        "tests",
    ),
    (
        "loop-plain-write-unmarked",
        "src/board.rs",
        "            self.marks = self.marks.wrapping_add(1);\n            self.t = t;\n            self.apu_pending += 1;",
        "            self.t = t;\n            self.apu_pending += 1;",
        "caught",
        "tests",
    ),
    (
        "loop-past-due",
        "src/board.rs",
        "        let mut last = self.apu_quiet_until.min(self.ppu_due - 1).min(end);",
        "        let mut last = self.apu_quiet_until.min(self.ppu_due + 2 * ct).min(end);",
        "caught",
    ),
    (
        "loop-past-quiet",
        "src/board.rs",
        "        let mut last = self.apu_quiet_until.min(self.ppu_due - 1).min(end);",
        "        let mut last = (self.apu_quiet_until + 3 * ct).min(self.ppu_due - 1).min(end);",
        "caught",
    ),
    (
        "loop-no-phase",
        "src/board.rs",
        "        if (n * cycles) & 1 != 0 {",
        "        if false {",
        "caught",
    ),
    (
        "loop-registers-uncompared",
        "src/system.rs",
        "            [cpu.a, cpu.x, cpu.y, cpu.s, cpu.p],",
        "            [0, 0, 0, 0, 0x20],",
        "caught",
    ),
    (
        "loop-apu-twice-threads",
        "src/board.rs",
        "                    self.apu_pending -= cycles as u32;\n",
        "",
        "caught",
        "threads",
    ),
    # Step 13 (threads): the output filter's work done ahead in the CPU thread's
    # waits reading the history a sample early.
    (
        "filter-ahead-history-threads",
        "src/apu.rs",
        "            let from = start.min(h);",
        "            let from = start.min(h).saturating_sub(1);",
        "caught",
        "threads",
    ),
    # Step 14: sprite evaluation's skip past sprites off the line (evaluate_skip).
    (
        "eval-skip-no-diagonal",
        "src/ppu.rs",
        "                address = (n << 2) | (address.wrapping_add(1) & 3);",
        "                address = (n << 2) | (address & 3);",
        "caught",
    ),
    (
        "eval-skip-no-oam2-write",
        "src/ppu.rs",
        "                self.oam_bus = value;\n                self.oam2[index] = value;\n",
        "                self.oam_bus = value;\n",
        "caught",
    ),
    # Step 15: the IRQ's bound kept from before a write at $8000-$FFFF changed it
    # (turbo-mmc3-midframe-irq), and the PPU's bound on A12's counted rises too
    # late: one window, one rise's dot, 3 a window with 8x16 sprites, the window
    # under way taken as spent (turbo-mmc3-8x16-irq).
    (
        "mmc3-due-before-write",
        "src/board.rs",
        "                // (turbo-mmc3-midframe-irq).\n                self.ppu_due = self.next_due();\n",
        "                // (turbo-mmc3-midframe-irq).\n",
        "caught",
    ),
    (
        "a12-bound-window-late",
        "src/ppu.rs",
        "        let k = first + (rises - 1) / per_window;",
        "        let k = first + rises / per_window;",
        "caught",
    ),
    (
        "a12-bound-rise-late",
        "src/ppu.rs",
        "        const RISE: i64 = 261;",
        "        const RISE: i64 = 268;",
        "caught",
    ),
    (
        "a12-8x16-three-a-window",
        "src/ppu.rs",
        "            0x20 | 0x28 => 4,",
        "            0x20 | 0x28 => 3,",
        "caught",
    ),
    (
        "a12-8x16-window-closed",
        "src/ppu.rs",
        "        let open = dot < LAST;",
        "        let open = false;",
        "caught",
    ),
    # The same with 8x8 sprites only, and slot 7's second latch forgotten
    # (turbo-mmc3-window-switch, turbo-mmc3-window-wake).
    (
        "a12-8x8-window-closed",
        "src/ppu.rs",
        "        let open = dot < LAST;",
        "        let open = per_window > 1 && dot < LAST;",
        "caught",
    ),
    (
        "a12-window-second-latch",
        "src/ppu.rs",
        "        const LAST: i64 = 319;",
        "        const LAST: i64 = 317;",
        "caught",
    ),
    # Step 16: MMC3 through the CHR view, its address latches at A12's level
    # skipped: the level not kept, the view's tiles with the background at $1000
    # or A12 high (turbo-mmc3-bg-switch).
    (
        "a12-level-not-kept",
        "src/ppu.rs",
        "            self.a12_level = Some(a12);\n",
        "",
        "caught",
    ),
    (
        "a12-view-tile-bg-1000",
        "src/ppu.rs",
        "                                || (self.a12_level == Some(0) && self.ctrl & 0x10 == 0))",
        "                                || self.a12_level == Some(0))",
        "caught",
        "tests",
    ),
    (
        "a12-view-tile-a12-high",
        "src/ppu.rs",
        "                                || (self.a12_level == Some(0) && self.ctrl & 0x10 == 0))",
        "                                || (self.a12_level.is_some() && self.ctrl & 0x10 == 0))",
        "caught",
        "tests",
    ),
    (
        "internal-status-bit",
        "src/ppu.rs",
        "                    self.status |= VBL;\n",
        "                    self.status |= VBL | 0x01;\n",
        "passes",
    ),
    # Step 18, a line's whole tiles in one loop (Ppu::tiles_run): sprite 0's hit not noted, the
    # fine scroll of 1 taken as 2, the pixel of the tile before the last from the wrong bit,
    # the attribute not left in the shifters, the nametable kept at column 31.
    (
        "tiles-run-sprite0-unseen",
        "src/ppu.rs",
        "                        if bg != 0 && sprite & IS_SPRITE0 != 0 {\n                            self.status |= SPRITE0;",
        "                        if false {\n                            self.status |= SPRITE0;",
        "caught",
    ),
    (
        "tiles-run-fine-1",
        "src/ppu.rs",
        "                let from = 4 * (fine - 1);",
        "                let from = 4 * (fine.max(2) - 1);",
        "caught",
    ),
    (
        "tiles-run-oldest-bit",
        "src/ppu.rs",
        "            oldest |= ((s >> 15) as u32) << (28 + plane);",
        "            oldest |= (((s >> 14) & 1) as u32) << (28 + plane);",
        "caught",
    ),
    (
        "tiles-run-shifter-byte",
        "src/ppu.rs",
        "            let r = (((bytes_before >> (8 * plane)) & 0xFF) << 8)",
        "            let r = (((bytes >> (8 * plane)) & 0xFF) << 8)",
        "caught",
    ),
    (
        "tiles-run-page-kept",
        "src/ppu.rs",
        "                v = (v & !0x1F) ^ 0x0400;\n                page = ciram_page(v);",
        "                v = (v & !0x1F) ^ 0x0400;",
        "caught",
    ),
    # Steps 19 and 20: a time's dots rounded up; an A12 fall's cycle not moved on (rounded up by
    # one it escapes every case here: tests of the arithmetic itself are in mmc3.rs).
    (
        "whole-dots-up",
        "src/ppu.rs",
        "        (time as u32 / ticks as u32) as i64",
        "        (time as u32).div_ceil(ticks as u32) as i64",
        "caught",
    ),
    (
        "mmc3-fall-not-moved",
        "src/cartridge/mmc3.rs",
        "        ready + (since as u32 / ticks as u32) as i64 * ticks",
        "        ready",
        "caught",
    ),
    # Step 21, sprite slots through the view: a slot past the sprites found drawn, the
    # pattern's latch three slots late for the cartridge, the flip forgotten; the next line's first tile with the
    # attribute of none.
    (
        "slot-view-empty-slot",
        "src/ppu.rs",
        "        if slot >= self.sprite_count {\n            (lo, hi) = (0, 0);\n        } else if",
        "        if slot > self.sprite_count {\n            (lo, hi) = (0, 0);\n        } else if",
        "caught",
    ),
    (
        "slot-view-a12-late",
        "src/ppu.rs",
        "            self.time = start + 4 * ticks;\n            self.ale(pattern);",
        "            self.time = start + 28 * ticks;\n            self.ale(pattern);",
        "caught",
    ),
    (
        "slot-view-no-flip",
        "src/ppu.rs",
        "        } else if attr & 0x40 != 0 {\n            (lo, hi)",
        "        } else if false {\n            (lo, hi)",
        "caught",
    ),
    (
        "first-tiles-no-attribute",
        "src/ppu.rs",
        "                self.at_lo = shifted(self.at_lo, alo, alo);",
        "                self.at_lo = shifted(self.at_lo, 0, 0);",
        "caught",
    ),
    # Step 22, the APU's quiet clocks by events: the slow channels on the other clocks, an
    # unheard noise channel's register left still, an unheard pulse's step too, a level kept for another DMC
    # output, the sample's clock one late.
    (
        "apu-events-phase",
        "src/apu.rs",
        "        let first = if self.put { 1 } else { 2 };\n        // How often",
        "        let first = if self.put { 2 } else { 1 };\n        // How often",
        "caught",
    ),
    (
        "apu-events-noise-still",
        "src/apu.rs",
        "            for _ in 0..times {\n                self.noise.shift = self.noise.shifted();\n            }\n",
        "            let _ = times;\n",
        "caught",
    ),
    (
        "apu-events-pulse-still",
        "src/apu.rs",
        "                pulse.step = (pulse.step + 7 * (times as usize & 7)) & 7;\n",
        "",
        "caught",
    ),
    (
        "apu-events-level-stale",
        "src/apu.rs",
        "        if self.dmc[at] != dmc {",
        "        if self.dmc[at] == u8::MAX {",
        "caught",
    ),
    (
        "apu-events-sample-late",
        "src/apu.rs",
        "(phase + least * rate < hz) as u32;",
        "(phase + least * rate <= hz + rate / 2) as u32;",
        "caught",
    ),
    # Step 23: the DMC's quiet stretch a clock too long, into its next request.
    (
        "dmc-quiet-long",
        "src/apu.rs",
        "        2 * before + if self.put { 0 } else { 1 }",
        "        2 * before + if self.put { 1 } else { 2 }",
        "caught",
    ),
    # Step 24, loops that read $2002: vblank's flag changed since the read, a line with sprite 0
    # on it not looked at. (A read that clears vblank's flag taken for one that changes nothing
    # is an equivalent mutant: the flag cannot be read set twice running.)
    (
        "poll-status-since",
        "src/board.rs",
        "            if (self.ppu.status ^ self.status_seen) & 0xE0 != 0 {",
        "            if false {",
        "caught",
    ),
    (
        "poll-sprite0-this-line",
        "src/ppu.rs",
        " || (!hit && self.sprite0_line) {",
        " {",
        "caught",
    ),
    # Step 25, a $2007 write's delayed effects made at once: into the palette (the backdrop), and across A12 on a board that watches it.
    # (Not here: the test that no event is pending. No program was found that writes $2007 so
    # soon after what schedules one, and a fault without it passes every case.)
    (
        "write-2007-palette",
        "src/ppu.rs",
        "            || v >= 0x3F00\n            || next & 0x3FFF >= 0x3F00\n",
        "",
        "caught",
    ),
    (
        "write-2007-drawing",
        "src/ppu.rs",
        "            || self.time + (DELAY_2007_INCREMENT + 2) * self.dot_ticks >= until\n            || self.rendering_now()\n",
        "            || self.time + (DELAY_2007_INCREMENT + 2) * self.dot_ticks >= until\n",
        "caught",
        "tests",
    ),
    # Step 26, `plain_until`: past the PPU's event, a plain write not marked for the waiting loops.
    (
        "plain-past-due",
        "src/board.rs",
        "            let until = self.apu_quiet_until.min(self.ppu_due - 1);",
        "            let until = self.apu_quiet_until.min(self.ppu_due + 40);",
        "caught",
    ),
    (
        "plain-write-unmarked",
        "src/board.rs",
        "self.ram_writes_pass {\n            self.marks = self.marks.wrapping_add(1);",
        "self.ram_writes_pass {",
        "caught",
    ),
    # What no game in the tables does, so caught by our own small programs (tests/waiting_loops.rs,
    # "tests"): a loop that reads $2007 or $4016, sprite 0's line one late, overflow with 8
    # sprites on the line, a $2007 write in the instruction a frame ends in.
    (
        "loop-register-read-unmarked",
        "src/board.rs",
        "        if stalled\n            || !(address < 0x2000\n                || (address >= 0x8000 && (address as u32) < self.prg_end)\n                || status)",
        "        if stalled\n            || !(address < 0x2000\n                || (address >= 0x8000 && (address as u32) < self.prg_end)\n                || status\n            || true)",
        "caught",
        "tests",
    ),
    (
        "poll-sprite0-line-late",
        "src/ppu.rs",
        "            end = end.min(first.max(sprite0) + 1);",
        "            end = end.min(first.max(sprite0) + 2);",
        "caught",
        "tests",
    ),
    (
        "poll-overflow-9",
        "src/ppu.rs",
        "                if there >= 8 {",
        "                if there >= 9 {",
        "caught",
        "tests",
    ),
    (
        "write-2007-frame-end",
        "src/board.rs",
        "                || self.ppu.frame >= self.run_frame\n",
        "",
        "caught",
        "tests",
    ),
    # Steps 28 and 29, the MMC5 late: the frame not left after three cycles without a fetch, its
    # IRQ's bound three lines late, $5204, the NMI vector and its registers without the fetches
    # before them, and the view it lends of the other CHR set or a tile short in the count.
    (
        "late-idle-long",
        "src/cartridge/mmc5.rs",
        "        if cycle(t) - cycle(self.late.last_read) > 3 {",
        "        if cycle(t) - cycle(self.late.last_read) > 300 {",
        "caught",
        "tests",
    ),
    (
        "late-irq-line-late",
        "src/cartridge/mmc5.rs",
        "        now + (lines - 1) * 106 * self.b.cpu_cycle_ticks",
        "        now + (lines + 2) * 106 * self.b.cpu_cycle_ticks",
        "caught",
        "tests",
    ),
    (
        "late-status-unsynced",
        "src/board.rs",
        "        if self.late_low && ((0x4020..0x6000).contains(&address) || address & 0xFFFE == 0xFFFA) {",
        "        if self.late_low && address & 0xFFFE == 0xFFFA {",
        "caught",
        "tests",
    ),
    (
        "late-vector-from-the-copy",
        "src/board.rs",
        "                self.prg_end = if self.late_low { 0xFFFA } else { 0x10000 };",
        "                self.prg_end = 0x10000;",
        "caught",
        "tests",
    ),
    (
        "late-registers-unsynced",
        "src/board.rs",
        "        let low = self.late_low && ((0x4020..0x6000).contains(&address) || address == 0x4014);",
        "        let low = false;",
        "caught",
        "tests",
    ),
    (
        "late-view-other-set",
        "src/cartridge/mmc5.rs",
        "                !sprites\n            } else {",
        "                sprites\n            } else {",
        "caught",
        "tests",
    ),
    (
        "late-view-uncounted",
        "src/cartridge/mmc5.rs",
        "        self.fetch += fetches;",
        "        self.fetch += fetches - 4;",
        "caught",
        "tests",
    ),
    # Steps 30 and 31, boards with a clock of their own: a VRC's IRQ expected a line late, the sum
    # taken quietly with a sound chip heard, and the board not clocked before a write.
    (
        "late-vrc-irq-a-line-late",
        "src/cartridge/konami.rs",
        "            ((self.prescaler as i64 + 341 * (clocks - 1)) + 2)",
        "            ((self.prescaler as i64 + 341 * clocks) + 2)",
        "caught",
        "tests",
    ),
    # (routed-sound-quiet was here: quiet clocks counted though a chip is heard. Since step 33
    # every board with a sound chip that catches up runs late, so the test in apu_reschedule
    # is only a guard for a board to come.)
    (
        "late-writes-untold",
        "src/board.rs",
        "        let told = self.late && (address >= 0x8000 || (self.late_low && sync));",
        "        let told = self.late && self.late_low;",
        "caught",
        "tests",
    ),
    # Step 32, the MMC2's view past a latching tile, the latch not told of it, and the background
    # at $1000 with A12 never seen to rise.
    (
        "latch-view-kept",
        "src/ppu.rs",
        "            if self.latching && (nt == 0xFD || nt == 0xFE) {",
        "            if false {",
        "caught",
        "tests",
    ),
    (
        "latch-view-untold",
        "src/ppu.rs",
        "        if matches!(address & 0x0FF0, 0x0FD0 | 0x0FE0) {",
        "        if false {",
        "caught",
        "tests",
    ),
    (
        "high-tiles-no-rise",
        "src/ppu.rs",
        "        if high {\n            self.time = t + 4 * self.dot_ticks;\n            self.ale(0x1000);\n        }\n",
        "",
        "caught",
    ),
    # Two that the review of f643806 found in it: a $2002 loop's bulk up to the end of the APU's
    # quiet window, so that an IRQ there leaves the latch's times old; and the MMC5 told of a
    # $2007 write below $2000 as of a read.
    (
        "loop-poll-no-hand-before-the-apu",
        "src/board.rs",
        "let event = self.apu_quiet_until.min(self.ppu_due).min(end);",
        "let event = self.ppu_due.min(end);",
        "caught",
        "tests",
    ),
    (
        "late-write-as-a-read",
        "src/ppu.rs",
        "self.cart.ppu_time_of_write(t);",
        "self.cart.ppu_time(t);",
        "caught",
        "tests",
    ),
    # Step 33, the APU's clocks between a heard sound chip's changes: the level taken a cycle
    # early; a chip that sounds taken for a silent one, by a write or from the start; a write
    # that the chip takes over a cycle later; a change of the level inside a stretch not seen;
    # a clock by itself without the level; the board clocked for its IRQ before the APU was.
    (
        "loud-level-a-cycle-early",
        "src/board.rs",
        "            self.ppu.cart.sound_until(first);\n",
        "            self.ppu.cart.sound_until(first + self.cycle_ticks);\n",
        "caught",
        "tests",
    ),
    (
        "loud-taken-for-silent",
        "src/board.rs",
        "        self.loud = self.route_audio && !self.ppu.cart.silent();\n",
        "        self.loud = false;\n",
        "caught",
        "tests",
    ),
    (
        "loud-taken-for-silent-from-the-start",
        "src/board.rs",
        "        self.loud = self.late && self.route_audio && !self.ppu.cart.silent();\n",
        "        self.loud = false;\n",
        "caught",
        "tests",
    ),
    (
        "loud-write-taken-over-at-once",
        "src/board.rs",
        "                // (A chip may take a write over in its next cycle only.)\n                self.ppu.cart.sound_until(t);\n",
        "",
        "caught",
        "tests",
    ),
    (
        "loud-change-unseen",
        "src/cartridge/connector.rs",
        "if self.expansion().to_bits() != level {",
        "if false && self.expansion().to_bits() != level {",
        "caught",
        "tests",
    ),
    (
        "loud-change-unseen-mmc5",
        "src/cartridge/mmc5.rs",
        "if self.sound.expansion.to_bits() != level {",
        "if false && self.sound.expansion.to_bits() != level {",
        "caught",
        "tests",
    ),
    (
        "loud-clock-without-the-level",
        "src/board.rs",
        "                self.apu.expansion = self.ppu.cart.expansion();\n                self.apu_at = t;\n",
        "                self.apu_at = t;\n",
        "caught",
        "tests",
    ),
    (
        "loud-irq-before-the-sound",
        "src/board.rs",
        "        if self.loud {\n            self.apu_flush();\n        }\n        self.ppu.cart.late_until(t + self.cycle_ticks);",
        "        self.ppu.cart.late_until(t + self.cycle_ticks);",
        "caught",
        "tests",
    ),
    # Step 18's run of whole tiles, the attribute of the next tile (`tile-attr-next` is the same
    # in the one tile a line that is drawn by itself).
    (
        "tiles-run-attr-next",
        "src/ppu.rs",
        "            at = (at_byte >> (((v >> 4) & 4) | (v & 2))) & 3;",
        "            at = (at_byte >> (((v >> 4) & 4) | ((v + 1) & 2))) & 3;",
        "caught",
        "tests",
    ),
    # Step 35, a run that catches up with something in the expansion port: a device that looks
    # at the PPU let through; the extra pads' strobe not waited for by plain cycles.
    (
        "expansion-that-looks-let-through",
        "src/peripherals.rs",
        "    fn looks_at_ppu(&self) -> bool {\n        true\n    }",
        "    fn looks_at_ppu(&self) -> bool {\n        false\n    }",
        "caught",
        "tests",
    ),
    (
        "plain-ignores-strobe",
        "src/board.rs",
        "            || self.strobe.is_some()\n",
        "",
        "caught",
        "tests",
    ),
    # Step 34, the MMC5's view by the row of nametables a line is in: always the upper two, and
    # a row that is not CIRAM (or its pages the other way round) taken for one that is.
    (
        "late-view-upper-row",
        "src/cartridge/mmc5.rs",
        "let row = (v >> 10) as usize & 2;",
        "let row = 0;",
        "caught",
        "tests",
    ),
    (
        "late-view-any-row",
        "src/cartridge/mmc5.rs",
        "            _ => return None,\n        };\n        let set_b",
        "            _ => VERTICAL,\n        };\n        let set_b",
        "caught",
        "tests",
    ),
    # Step 36, nametables in CHR through the view: the two pages the other way round, and CIRAM
    # read in their place.
    (
        "chr-pages-swapped",
        "src/cartridge/banked.rs",
        "let i = pages[(page >> 10) & 1] + offset;",
        "let i = pages[!(page >> 10) & 1] + offset;",
        "caught",
        "tests",
    ),
    (
        "chr-pages-from-ciram",
        "src/cartridge/sunsoft.rs",
        "        if !self.rom_nametables {\n            return Some(view);",
        "        if true {\n            return Some(view);",
        "caught",
        "tests",
    ),
    # Step 37, the MMC5's extended attributes through the view: the plain view lent in their
    # place, the tile's colours without its bank, the byte the board remembers not kept, and
    # the place it is of taken a tile late.
    (
        "extended-as-plain",
        "src/cartridge/mmc5.rs",
        "        if self.exram_mode == 1 && !sprites {\n            return view",
        "        if false {\n            return view",
        "caught",
        "tests",
    ),
    (
        "extended-no-bank",
        "src/cartridge/banked.rs",
        "let bank = high | (byte as usize & 0x3F);",
        "let bank = high;",
        "caught",
        "tests",
    ),
    (
        "extended-byte-not-kept",
        "src/cartridge/mmc5.rs",
        "            self.ext_tile = self.exram[v as usize & 0x3FF];\n        }\n        self.fetch",
        "        }\n        self.fetch",
        "caught",
        "tests",
    ),
    (
        "extended-place-late",
        "src/ppu.rs",
        "            v => v - 1,\n        };\n        self.cart",
        "            v => v,\n        };\n        self.cart",
        "caught",
        "tests",
    ),
]


def run(command: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(command, cwd=kwargs.pop("cwd", ROOT), text=True,
                          capture_output=True, **kwargs)


def limit_cpu() -> None:
    """A fault may loop for ever (two threads that no longer wait for each other): each
    case has five minutes of CPU time, where a sound one takes seconds. Then it is killed,
    and so differs. (Inherited by the traces famicom-lockstep starts; not on Windows.)"""
    import resource
    resource.setrlimit(resource.RLIMIT_CPU, (300, 300))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--jobs", default=os.environ.get("JOBS", "4"))
    parser.add_argument("--only")
    parser.add_argument("--cases", default=os.environ.get("CASES", "scripts/cases-turbo.tsv"))
    args = parser.parse_args()

    oracle = ROOT / f"external/oracle-target/release/famicom-trace{EXE}"
    lockstep = ROOT / f"target/release/famicom-lockstep{EXE}"
    if not oracle.is_file() or not lockstep.is_file():
        print("run scripts/turbo-gate.sh first (it builds the oracle and famicom-lockstep)")
        return 2
    work = ROOT / "external/faults-src"
    head = run(["git", "rev-parse", "HEAD"]).stdout.strip()
    if not work.is_dir():
        run(["git", "worktree", "add", "--detach", str(work), head])
    target = ROOT / "external/faults-target"

    # The table's case names, in order (comments and blank lines skipped).
    names = [line.split("\t")[0] for line in Path(args.cases).read_text(encoding="utf-8").splitlines()
             if line.strip() and not line.startswith("#")]
    results = []
    for fault in FAULTS:
        name, file, text, replacement, expected = fault[:5]
        features = fault[5] if len(fault) > 5 else None
        if args.only and args.only not in name:
            continue
        run(["git", "checkout", "-q", "--detach", "--force", head], cwd=work)
        path = work / file
        source = path.read_text(encoding="utf-8")
        if source.count(text) != 1:
            print(f"{name}: the text to change occurs {source.count(text)} times in {file}")
            return 2
        path.write_text(source.replace(text, replacement), encoding="utf-8", newline="")
        if features == "tests":
            # Judged by the crate's own test programs, not by the case table.
            test = run(["cargo", "test", "-q", "--release", "--test", "waiting_loops",
                        "--manifest-path", str(work / "Cargo.toml"), "--target-dir", str(target)])
            if "could not compile" in test.stderr:
                print(f"{name}: build failed\n{test.stderr[-2000:]}")
                return 2
            outcome = "caught" if test.returncode != 0 else "passes"
            verdict = "ok" if outcome == expected else "WRONG"
            results.append((name, expected, outcome, 0, "-", verdict))
            print(f"{name}: {outcome} by tests/waiting_loops.rs, expected {expected}: {verdict}", flush=True)
            continue
        build = run(["cargo", "build", "-q", "--release", "--bin", "famicom-trace",
                     "--manifest-path", str(work / "Cargo.toml"), "--target-dir", str(target)]
                    + (["--features", features] if features else []))
        # A fault in a capability's code is judged with the capability on.
        env = dict(os.environ)
        if features == "threads":
            env["FAMICOM_TURBO_THREADS"] = "1"
        else:
            env.pop("FAMICOM_TURBO_THREADS", None)
        if build.returncode != 0:
            print(f"{name}: build failed\n{build.stderr[-2000:]}")
            return 2
        gate = run([str(lockstep), "--cases", args.cases, "--oracle", str(oracle),
                    "--trace", str(target / f"release/famicom-trace{EXE}"),
                    "--observable", "--jobs", str(args.jobs)], env=env,
                   preexec_fn=limit_cpu if os.name == "posix" else None)
        # Counted by case name (a faulted run's crash prints unindented lines too):
        # a case is identical when its own line says so.
        identical = {l.split(": ")[0] for l in gate.stdout.splitlines()
                     if l.endswith(")") and ": observably identical" in l}
        cases = names
        differing = [n for n in names if n not in identical]
        outcome = "caught" if gate.returncode != 0 else "passes"
        verdict = "ok" if outcome == expected else "WRONG"
        first = differing[0] if differing else "-"
        results.append((name, expected, outcome, len(differing), first, verdict))
        note = ""
        if expected == "passes":
            # The same change against the full trace: it must differ there, or the
            # case proves nothing about the observable filter.
            full = run([str(lockstep), "--cases", args.cases, "--oracle", str(oracle),
                        "--trace", str(target / f"release/famicom-trace{EXE}"),
                        "--jobs", str(args.jobs)])
            full_cases = [l for l in full.stdout.strip().splitlines()[:-1] if not l.startswith(" ")]
            full_diff = sum(1 for l in full_cases if "identical" not in l)
            note = f"; the full trace differs in {full_diff} of {len(full_cases)}"
            if full_diff == 0:
                verdict = "WRONG (the full trace does not see it either)"
        print(f"{name}: {outcome} ({len(differing)} of {len(cases)} cases differ; first {first}{note}) "
              f"expected {expected}: {verdict}", flush=True)
        run(["git", "checkout", "-q", "--force", "--", file], cwd=work)

    wrong = [r for r in results if r[5] != "ok"]
    print(f"{len(results) - len(wrong)} of {len(results)} as expected")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
