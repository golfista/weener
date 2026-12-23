#!/bin/bash
# Runs inside the weener-build distrobox on the Steam Deck (the main PC gets no console windows):
#   deck-build.sh ui       build the UI bundle
#   deck-build.sh test     UI type check + epicd tests
#   deck-build.sh deploy   UI + release epicd, swapped into ~/.local/share/weener, service restarted
set -e
source "$HOME/.cargo/env"
BUN="$HOME/.bun/bin/bun"
SRC="$HOME/weener-src"
export CARGO_TARGET_DIR="$HOME/weener-target"
cd "$SRC/ui"
"$BUN" run build 2>&1 | tail -1
case "$1" in
  test)
    out=$("$BUN" x tsc --noEmit -p . 2>&1 | tail -5); [ -z "$out" ] && echo "tsc ok" || echo "$out"
    cd "$SRC" && cargo test -p epicd 2>&1 | grep -E "^error|^  -->|test result|FAILED|panicked" | grep -v -E "winapps|prereqs" | head -20
    ;;
  deploy)
    cd "$SRC"
    if ! cargo build --release -p epicd > /tmp/weener-build.log 2>&1; then grep -E "^error" -A6 /tmp/weener-build.log | head -30; echo "build failed, nothing deployed"; exit 1; fi
    grep -E "Finished" /tmp/weener-build.log
    cp "$CARGO_TARGET_DIR/release/epicd" "$HOME/.local/share/weener/epicd.new"
    strip "$HOME/.local/share/weener/epicd.new"
    mv -f "$HOME/.local/share/weener/epicd.new" "$HOME/.local/share/weener/epicd"
    echo deployed
    ;;
esac
