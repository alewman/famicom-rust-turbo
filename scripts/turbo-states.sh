#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Turbo's save-state check (docs/observable-contract.md, "Save states"): on every
# ROM of a case table (and any ROMs given), turbo's state equals the oracle's byte
# for byte at a mid-frame boundary, and each loads into the other and continues
# observably identically (tools/state-equal).
#
#     scripts/turbo-states.sh [ROM...]   [AT=120 TO=240 CASES=scripts/cases-turbo.tsv]
#
# NES_TEST_ROMS as famicom-lockstep takes it (the directory holding nes-test-roms/).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
source scripts/oracle.env
# Turbo's own probe ROMs, into $PROBES (external/probes by default).
py=$(for c in python3 python; do "$c" --version >/dev/null 2>&1 && { echo "$c"; break; }; done)
"$py" scripts/make_turbo_probes.py "${PROBES:-$ROOT/external/probes}" >/dev/null
if ! git merge-base --is-ancestor "$ORACLE_REV" HEAD; then
    echo "ORACLE_REV $ORACLE_REV is not in HEAD's history: merge it or fix scripts/oracle.env" >&2
    exit 2
fi
src="$ROOT/external/oracle-src"
if [ ! -d "$src" ]; then
    git worktree add --detach "$src" "$ORACLE_REV" >/dev/null
elif [ "$(git -C "$src" rev-parse HEAD)" != "$ORACLE_REV" ]; then
    git -C "$src" checkout -q --detach "$ORACLE_REV"
fi
cargo build -q --release --manifest-path tools/state-equal/Cargo.toml \
    --target-dir "$ROOT/external/state-equal-target"
exe=""
[ -f external/state-equal-target/release/state-equal.exe ] && exe=".exe"
roms="${NES_TEST_ROMS:-$ROOT/../famicom-rust/external/famicom-python/tests/test_roms}"
mapfile -t list < <(grep -v '^#' "${CASES:-scripts/cases-turbo.tsv}" | cut -f3 \
    | sed "s|\$NES_TEST_ROMS|$roms|; s|\$PROBES|${PROBES:-$ROOT/external/probes}|" | sort -u)
echo "turbo $(git rev-parse --short HEAD) against famicom-rust-fast ${ORACLE_REV:0:7}"
exec "external/state-equal-target/release/state-equal$exe" \
    --at "${AT:-120}" --to "${TO:-240}" "${list[@]}" "$@"
