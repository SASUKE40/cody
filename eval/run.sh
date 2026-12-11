#!/usr/bin/env bash
# Build a static Linux Cody and run it on Terminal-Bench 2.1 tasks with Harbor.
#   eval/run.sh                      # fix-git, 5 attempts
#   TASK='fix-*' ATTEMPTS=3 eval/run.sh --ak effort=xhigh
# Needs: harbor, Docker (or -e runta), and ANTHROPIC_API_KEY or CODY_ANTHROPIC_API_KEY
# (use the CODY_ name where the host reserves ANTHROPIC_*). Extra args go to `harbor run`.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=x86_64-unknown-linux-musl
if [[ "$(uname -s)" == Linux && "$(uname -m)" == x86_64 ]]; then
  rustup target add "$TARGET" >/dev/null
  CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-gcc}" cargo build --release --target "$TARGET"
else
  # Elsewhere (e.g. macOS) cross-compile with cargo-zigbuild: `cargo install cargo-zigbuild` and install zig.
  cargo zigbuild --release --target "$TARGET"
fi

: "${CODY_ANTHROPIC_API_KEY:-${ANTHROPIC_API_KEY:-${CODY_ANTHROPIC_AUTH_TOKEN:-${ANTHROPIC_AUTH_TOKEN:?set ANTHROPIC_API_KEY or CODY_ANTHROPIC_API_KEY}}}}"
PYTHONPATH=eval${PYTHONPATH:+:$PYTHONPATH} harbor run \
  -d "${DATASET:-terminal-bench/terminal-bench-2-1}" \
  -i "${TASK:-fix-git}" \
  -k "${ATTEMPTS:-5}" \
  --agent-import-path cody_harbor:Cody \
  -m "anthropic/${MODEL:-claude-opus-5-5}" \
  "$@"
