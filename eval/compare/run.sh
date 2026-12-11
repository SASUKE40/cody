#!/usr/bin/env bash
# Run eval/compare/fix-git-opus-5-5.yaml (or the config you give) with Harbor.
#   eval/compare/run.sh [config.yaml] [harbor run args...]
# Needs: harbor[runta], RUNTA_TOKEN, and ANTHROPIC_API_KEY or CODY_ANTHROPIC_API_KEY.
set -euo pipefail
cd "$(dirname "$0")/../.."
CONFIG="${1:-eval/compare/fix-git-opus-5-5.yaml}"
[[ $# -gt 0 ]] && shift

TARGET=x86_64-unknown-linux-musl
rustup target add "$TARGET" >/dev/null
CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-gcc}" cargo build --release --target "$TARGET"

KEY="${CODY_ANTHROPIC_API_KEY:-${ANTHROPIC_API_KEY:?set ANTHROPIC_API_KEY or CODY_ANTHROPIC_API_KEY}}"
export ANTHROPIC_API_KEY="$KEY" LLM_API_KEY="$KEY"   # OpenHands reads LLM_API_KEY
PYTHONPATH=eval:eval/compare${PYTHONPATH:+:$PYTHONPATH} harbor run -c "$CONFIG" "$@"
