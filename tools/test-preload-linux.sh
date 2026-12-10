#!/bin/bash
# End-to-end test of the Linux loader (loader/linux): a stand-in Steam web helper, the real epicd.
# Build first: cargo build --release -p weener-preload -p epicd (CARGO_TARGET_DIR=$HOME/weener-target).
# Run on Linux (or WSL): bash tools/test-preload-linux.sh
set -u
T=$(mktemp -d)
S="$T/steam"
mkdir -p "$S/ubuntu12_64" "$S/weener/logs"
cp "$HOME/weener-target/release/epicd" "$S/weener/epicd"
cat > "$S/ubuntu12_64/steamwebhelper" <<'HELPER'
#!/bin/bash
# Stand-in for Steam's browser process: record args and fds, read epicd's first CDP message.
OUT="$(dirname "$0")/../got.txt"
{ echo "args: $*"; echo "fd3: $(readlink /proc/$$/fd/3)"; echo "fd4: $(readlink /proc/$$/fd/4)"; } > "$OUT"
IFS= read -r -d '' msg <&3
echo "first CDP message: $msg" >> "$OUT"
sleep 2
HELPER
chmod +x "$S/ubuntu12_64/steamwebhelper"
LD_PRELOAD="$HOME/weener-target/release/libweener.so" bash -c "exec '$S/ubuntu12_64/steamwebhelper' -lang=en"
sleep 1
echo "== stand-in web helper saw:"; cat "$S/got.txt"
echo "== epicd log:"; head -5 "$S/weener/logs/epicd.log" 2>/dev/null || echo "(no epicd log)"
echo "== without the library (control):"
bash -c "exec '$S/ubuntu12_64/steamwebhelper' -lang=en" & sleep 0.5; head -1 "$S/got.txt"; kill %1 2>/dev/null
pkill -f "$S/weener/epicd" 2>/dev/null; rm -rf "$T"
