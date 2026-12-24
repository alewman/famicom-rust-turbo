#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# The worker's hand-overs (src/worker.rs, feature `threads`) under ThreadSanitizer: it
# judges by what the atomics order, not by what this machine's memory happens to do, so
# it sees what a weaker machine (the 3DS's ARM11) could.
#
#     scripts/threads-race.sh [ROM...]     (default: turbo's own probes; FRAMES=300)
#
# Red on any report. The sanitizer is an unstable compiler option: RUSTC_BOOTSTRAP
# lets the stable compiler take it, for this build only (its own target folder; std is
# not instrumented). The picture and sound are turbo-gate.sh's to judge.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
host=$(rustc -vV | sed -n 's/^host: //p')
RUSTC_BOOTSTRAP=1 CARGO_PROFILE_RELEASE_LTO=off \
    RUSTFLAGS="-Zsanitizer=thread -Cunsafe-allow-abi-mismatch=sanitizer" \
    cargo build -q --release --features threads --bin famicom-trace \
    --target "$host" --target-dir external/tsan-target
if [ $# -eq 0 ]; then
    python3 scripts/make_turbo_probes.py external/probes >/dev/null
    set -- external/probes/turbo-*.nes
fi
failed=0
for rom in "$@"; do
    log=external/tsan.log
    if FAMICOM_TURBO_THREADS=1 "external/tsan-target/$host/release/famicom-trace" "$rom" \
        --slices "${FRAMES:-300}" --out external/tsan.trace >"$log" 2>&1; then
        echo "$(basename "$rom"): no race"
    else
        echo "$(basename "$rom"): $(grep -c 'WARNING: ThreadSanitizer' "$log" || true) reports ($log)"
        failed=1
        break
    fi
done
exit "$failed"
