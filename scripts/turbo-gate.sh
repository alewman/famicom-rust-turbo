#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Turbo's gate (docs/observable-contract.md): every case of a table run on this
# board and on the oracle (famicom-rust-fast's famicom-trace at scripts/oracle.env's
# ORACLE_REV, built here in external/), compared on the observables only.
#
#     scripts/turbo-gate.sh [famicom-lockstep arguments, e.g. --only TEXT --jobs N]
#
# CASES (default scripts/cases-turbo.tsv) and JOBS (default 4) from the environment;
# NES_TEST_ROMS as famicom-lockstep takes it (the directory holding nes-test-roms/).
# On the Linux machine the same comparison against the reference's cached traces is
# `famicom-lockstep --cases TSV --cache DIR --observable`.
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
cargo build -q --release --bin famicom-trace --manifest-path "$src/Cargo.toml" \
    --target-dir "$ROOT/external/oracle-target"
# TURBO_FEATURES (e.g. "threads", with FAMICOM_TURBO_THREADS=1) builds this tree's
# famicom-trace with them, to gate a capability as the default build is gated.
cargo build -q --release --bin famicom-trace --bin famicom-lockstep ${TURBO_FEATURES:+--features "$TURBO_FEATURES"}
exe=""
[ -f target/release/famicom-trace.exe ] && exe=".exe"
echo "turbo $(git rev-parse --short HEAD) against famicom-rust-fast ${ORACLE_REV:0:7}"
exec target/release/famicom-lockstep$exe \
    --cases "${CASES:-scripts/cases-turbo.tsv}" \
    --oracle "external/oracle-target/release/famicom-trace$exe" \
    --trace "target/release/famicom-trace$exe" \
    --observable --jobs "${JOBS:-4}" "$@"
