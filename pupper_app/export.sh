#!/usr/bin/env bash
#
# Exporter for the Pupper Link desktop app (macOS and Linux).
#
# Tauri cannot cross-compile: the installer it produces always targets the OS
# doing the building. So this menu builds *this* machine's bundle natively and
# prints what to run on the other platforms instead of pretending otherwise.
#
# The first export installs the npm and cargo dependencies, which takes a few
# minutes; later exports reuse them.
#
# macOS users can double-click export.command instead, which just forwards here.

set -euo pipefail

cd "$(dirname "$0")"
APP_DIR="$(pwd)"

# ------------------------------------------------------------------ utilities
say() { printf '%s\n' "$*"; }
hr() { printf '%s\n' "------------------------------------------------------------"; }

fail() {
    hr
    say "ERROR: $*"
    hr
    say "Press Enter to close…"
    read -r _ || true
    exit 1
}

pause() {
    printf '\nPress Enter to return to the menu…'
    read -r _ || true
}

have() { command -v "$1" >/dev/null 2>&1; }

host_os() {
    case "$(uname -s)" in
        Darwin) echo macos ;;
        Linux) echo linux ;;
        MINGW* | MSYS* | CYGWIN*) echo windows ;;
        *) echo unknown ;;
    esac
}

HOST="$(host_os)"

# ------------------------------------------------------------------ dependencies
require_tools() {
    local missing=()
    have node || missing+=("node 18+  (https://nodejs.org)")
    have npm || missing+=("npm")
    have cargo || missing+=("Rust     (curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh)")
    have rustc || missing+=("rustc")

    if [ "$HOST" = macos ] && ! xcode-select -p >/dev/null 2>&1; then
        missing+=("Xcode Command Line Tools  (xcode-select --install)")
    fi

    if [ "${#missing[@]}" -gt 0 ]; then
        hr
        say "Missing prerequisites:"
        printf '  - %s\n' "${missing[@]}"
        hr
        fail "install the tools above, then run this again"
    fi
}

# ``npm ci`` is reproducible but needs package-lock.json to be present and in
# sync; fall back to ``npm install`` so a hand-edited package.json still works.
install_node_deps() {
    if [ -d "$APP_DIR/node_modules" ]; then
        say "npm dependencies already installed."
        return
    fi
    hr
    say "Installing npm dependencies…"
    hr
    if [ -f "$APP_DIR/package-lock.json" ]; then
        npm ci || npm install
    else
        npm install
    fi
}

# Tauri runs ``cargo build`` for us, but fetching the crates first keeps the
# first real build from looking hung. Failures here are not fatal: cargo will
# retry during the build itself and print a better message.
warm_cargo_cache() {
    say "Fetching Rust crates…"
    ( cd "$APP_DIR/src-tauri" && cargo fetch ) || say "warning: cargo fetch failed, the build will retry"
}

# ------------------------------------------------------------------ build
# build_bundle <bundles> <description>
build_bundle() {
    local bundles="$1" description="$2"
    hr
    say "Building $description"
    say "  npx tauri build --bundles $bundles"
    hr
    npx tauri build --bundles "$bundles" || fail "build failed, see the log above"

    hr
    say "Done. Artefacts:"
    local found=0
    while IFS= read -r -d '' artefact; do
        say "  $artefact"
        found=1
    done < <(find "$APP_DIR/src-tauri/target/release/bundle" -maxdepth 3 \
        \( -name '*.dmg' -o -name '*.app' -o -name '*.AppImage' -o -name '*.deb' \
           -o -name '*.rpm' -o -name '*.msi' -o -name '*.exe' \) -print0 2>/dev/null)
    [ "$found" -eq 1 ] || say "  (nothing found — did the target list match this OS?)"
    hr
}

build_macos() {
    [ "$HOST" = macos ] || not_this_platform "macOS" "a macOS machine"
    build_bundle "app,dmg" "macOS .app and .dmg (ad-hoc signed, not notarised)"
}

build_windows() {
    [ "$HOST" = windows ] || not_this_platform "Windows" "a Windows machine"
    build_bundle "nsis" "Windows NSIS installer (.exe)"
}

build_linux() {
    [ "$HOST" = linux ] || not_this_platform "Linux" "a Linux machine"
    build_bundle "appimage,deb" "Linux AppImage and .deb"
}

not_this_platform() {
    local wanted="$1" where="$2"
    hr
    say "This machine is $HOST, so it cannot produce $wanted installers."
    say "Tauri bundles the OS it is built on and has no cross-compiler."
    hr
    say "Build $wanted by either:"
    say "  1) running the exporter on $where, or"
    say "  2) pushing the repo — .github/workflows/pupper-app.yml builds every"
    say "     platform on GitHub's runners and attaches the artefacts to a release."
    hr
    fail "nothing to build here"
}

# ------------------------------------------------------------------ checks
run_tests() {
    hr
    say "TypeScript type check"
    hr
    ( cd "$APP_DIR" && npx tsc --noEmit ) || fail "the frontend does not type check"

    hr
    say "Rust unit tests"
    hr
    ( cd "$APP_DIR/src-tauri" && cargo test ) || fail "the Rust tests failed"

    hr
    say "All checks passed."
    hr
}

dev_mode() {
    hr
    say "Starting the app in dev mode (hot reload). Close the window to return."
    hr
    npx tauri dev || true
}

# ------------------------------------------------------------------ menu
menu() {
    while true; do
        hr
        say "  Mini Pupper — Pupper Link app exporter"
        say "  $APP_DIR"
        say "  host: $HOST"
        hr
        say "  1) Export for macOS        (.app + .dmg)"
        say "  2) Export for Windows      (.exe installer)"
        say "  3) Export for Linux        (AppImage + .deb)"
        say "  4) Type check + unit tests"
        say "  5) Run in dev mode"
        say "  0) Quit"
        hr
        printf 'Choose: '
        read -r choice || exit 0

        case "$choice" in
            1) build_macos; pause ;;
            2) build_windows; pause ;;
            3) build_linux; pause ;;
            4) run_tests; pause ;;
            5) dev_mode; pause ;;
            0) exit 0 ;;
            *) say "Unknown option: $choice" ;;
        esac
    done
}

require_tools
install_node_deps
warm_cargo_cache
menu
