#!/bin/sh
# The release workflow pins this installer to the version it ships with.
set -eu

version=v0.2.0
url=https://github.com/SASUKE40/cody/releases/download/$version

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

install_cody() {
    case "$(uname -s)" in
        Linux) os=linux ;;
        Darwin) os=macos ;;
        *) fail "Cody supports Linux and macOS." ;;
    esac
    case "$(uname -m)" in
        x86_64|amd64) arch=x86_64 ;;
        arm64|aarch64) arch=arm64 ;;
        *) fail "Cody needs an x86-64 or ARM64 processor." ;;
    esac
    command -v python3 >/dev/null || fail "Install Python 3 first, then run this installer again."
    asset=cody-$os-$arch
    bin=${CODY_INSTALL_DIR:-"$HOME/.local/bin"}
    mkdir -p "$bin"
    [ ! -d "$bin/cody" ] || fail "$bin/cody is a directory."
    tmp=$(mktemp -d "$bin/.cody.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    curl -fsSL "$url/$asset" -o "$tmp/$asset"
    curl -fsSL "$url/SHA256SUMS" -o "$tmp/SHA256SUMS"
    (
        cd "$tmp"
        awk -v name="$asset" '$2 == name { print $1 "  " name }' SHA256SUMS >check
        if command -v sha256sum >/dev/null; then
            sha256sum -c check
        else
            shasum -a 256 -c check
        fi
    )
    chmod 755 "$tmp/$asset"
    mv -f "$tmp/$asset" "$bin/cody"
    printf 'Installed Cody %s at %s/cody\n' "$version" "$bin"
    # shellcheck disable=SC2016
    case ":$PATH:" in
        *:"$bin":*) ;;
        *) printf 'Add Cody to your PATH with\n  export PATH="%s:$PATH"\n' "$bin" ;;
    esac
    printf 'Run cody --providers to choose a model.\n'
}

install_cody
