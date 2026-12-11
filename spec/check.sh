#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

find_tla2tools() {
    if [[ -n "${TLA2TOOLS_JAR:-}" && -f "$TLA2TOOLS_JAR" ]]; then
        echo "$TLA2TOOLS_JAR"
        return 0
    fi
    for p in \
        /opt/tlaplus/tla2tools.jar \
        /usr/local/lib/tla2tools.jar \
        /usr/share/java/tla2tools.jar \
        "$HOME/.local/share/tlaplus/tla2tools.jar" \
        "$HOME/tla2tools.jar"
    do
        if [[ -f "$p" ]]; then
            echo "$p"
            return 0
        fi
    done
    return 1
}

if JAR="$(find_tla2tools)"; then
    run_tlc() {
        java -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers auto -cleanup -metadir "$TMP_META" "$@"
    }
elif command -v tlc >/dev/null 2>&1; then
    run_tlc() {
        tlc -workers auto -cleanup -metadir "$TMP_META" "$@"
    }
else
    echo "error: tla2tools.jar (or tlc) not found." >&2
    echo "Download tla2tools.jar from https://github.com/tlaplus/tlaplus/releases and set TLA2TOOLS_JAR." >&2
    exit 1
fi

TMP_META="$(mktemp -d)"
trap 'rm -rf "$TMP_META"' EXIT

echo "==> Checking HistoryValidationCheck.tla (exhaustive history validation)"
run_tlc -config HistoryValidationCheck.cfg HistoryValidationCheck.tla

echo "==> Checking Cody.tla (MaxTurns=3, MaxApiAttempts=3, MaxCallsPerTurn=2)"
run_tlc -config Cody.cfg Cody.tla

echo "==> Checking Cody.tla (MaxTurns=0 boundary case)"
run_tlc -config CodyZeroTurns.cfg Cody.tla

echo "All TLA+ checks passed."
