#!/bin/sh
# Builds the Reqster .deb package and AppImage from a release build.
#
#   packaging/linux/package.sh <build-dir> <version> <output-dir>
#
# The build dir is the one that holds reqster and reqster-cli (for example
# target/release). The AppImage needs appimagetool: it is taken from the
# APPIMAGETOOL variable or from PATH. Without it, only the .deb is built.
set -eu

build="$1"
version="${2#v}"
out="$3"
root="$(cd "$(dirname "$0")/../.." && pwd)"
icons="$root/crates/reqster-gpui/assets/icon"
id="dev.reqster.Reqster"
deb_arch="amd64"
ai_arch="x86_64"

mkdir -p "$out"
out="$(cd "$out" && pwd)"
tmp="$(mktemp -d /tmp/reqster-package.XXXXXX)"
trap 'case "$tmp" in /tmp/reqster-package.*) rm -rf -- "$tmp";; esac' EXIT

# Copies binaries, icon and menu entry into a /usr-like prefix.
install_files() {
  pre="$1"
  install -Dm755 "$build/reqster" "$pre/bin/reqster"
  install -Dm755 "$build/reqster-cli" "$pre/bin/reqster-cli"
  install -Dm644 "$root/packaging/linux/$id.desktop" "$pre/share/applications/$id.desktop"
  for t in 16 24 32 48 64 128 256 512; do
    install -Dm644 "$icons/reqster-$t.png" "$pre/share/icons/hicolor/${t}x${t}/apps/$id.png"
  done
  install -Dm644 "$icons/reqster.svg" "$pre/share/icons/hicolor/scalable/apps/$id.svg"
}

# --- .deb ---------------------------------------------------------------
deb="$tmp/deb"
install_files "$deb/usr"
install -Dm644 "$root/README.md" "$deb/usr/share/doc/reqster/README.md"
size="$(du -sk "$deb/usr" | cut -f1)"
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: reqster
Version: $version
Section: devel
Priority: optional
Architecture: $deb_arch
Installed-Size: $size
Depends: libc6 (>= 2.35), libxcb1, libxkbcommon0, libxkbcommon-x11-0, libfontconfig1, libvulkan1
Recommends: libwayland-client0, mesa-vulkan-drivers | vulkan-icd
Maintainer: pdf3rn <pdf3rn@users.noreply.github.com>
Homepage: https://github.com/pdf3rn/reqster
Description: Desktop API client written in Rust
 Test HTTP, GraphQL, WebSocket, SSE and gRPC APIs with collections,
 environments, history, scripts and code generation. Includes the
 reqster-cli terminal tool.
CONTROL
dpkg-deb --root-owner-group --build "$deb" "$out/reqster_${version}_${deb_arch}.deb" >/dev/null
echo "Done: $out/reqster_${version}_${deb_arch}.deb"

# --- AppImage -----------------------------------------------------------
tool="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [ -z "$tool" ]; then
  echo "No appimagetool: skipping the AppImage."
  exit 0
fi
app="$tmp/Reqster.AppDir"
install_files "$app/usr"
cp "$app/usr/share/applications/$id.desktop" "$app/$id.desktop"
cp "$icons/reqster-256.png" "$app/$id.png"
ln -s "$id.png" "$app/.DirIcon"
cat > "$app/AppRun" <<'APPRUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
export XDG_DATA_DIRS="$here/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "$here/usr/bin/reqster" "$@"
APPRUN
chmod 755 "$app/AppRun"
if ! ARCH="$ai_arch" APPIMAGE_EXTRACT_AND_RUN=1 VERSION="$version" \
  "$tool" --no-appstream "$app" "$out/Reqster-${version}-${ai_arch}.AppImage" >"$tmp/log" 2>&1; then
  cat "$tmp/log"
  echo "appimagetool failed"
  exit 1
fi
echo "Done: $out/Reqster-${version}-${ai_arch}.AppImage"
