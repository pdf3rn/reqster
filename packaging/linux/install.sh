#!/bin/sh
# Installs Reqster for the current user: binary, icon and menu entry.
set -e
root="$(cd "$(dirname "$0")/../.." && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$HOME/.local/bin" "$data/applications"
bin="${CARGO_TARGET_DIR:-$root/target}/release/reqster"
[ -x "$bin" ] || { echo "Cannot find $bin. Build it first with: cargo build --release"; exit 1; }
install -m 755 "$bin" "$HOME/.local/bin/reqster"
for t in 16 24 32 48 64 128 256 512; do
  mkdir -p "$data/icons/hicolor/${t}x${t}/apps"
  install -m 644 "$root/crates/reqster-gpui/assets/icon/reqster-$t.png" \
    "$data/icons/hicolor/${t}x${t}/apps/dev.reqster.Reqster.png"
done
mkdir -p "$data/icons/hicolor/scalable/apps"
install -m 644 "$root/crates/reqster-gpui/assets/icon/reqster.svg" \
  "$data/icons/hicolor/scalable/apps/dev.reqster.Reqster.svg"
install -m 644 "$root/packaging/linux/dev.reqster.Reqster.desktop" "$data/applications/"
command -v update-desktop-database >/dev/null && update-desktop-database "$data/applications" || true
[ -f "$data/icons/hicolor/index.theme" ] && command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "$data/icons/hicolor" || true
echo "Done: Reqster now shows up in the applications menu."
