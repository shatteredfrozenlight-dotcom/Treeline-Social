#!/usr/bin/env bash
# Type-checks the Windows Bluetooth / Wi-Fi Direct code on Linux (see tools/wincheck/README.md).
set -euo pipefail
cd "$(dirname "$0")/../tools/wincheck"
RUSTFLAGS="--cfg windows -A explicit_builtin_cfgs_in_flags" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/treeline-wincheck}" \
  cargo clippy -q -- -D warnings -A clippy::all -W clippy::correctness -W clippy::suspicious -W clippy::style
echo "Windows radio code type-checks."
