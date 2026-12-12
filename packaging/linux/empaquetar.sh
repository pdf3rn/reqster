#!/bin/sh
# Arma el paquete .deb y el AppImage de Reqster a partir de un build release.
#
#   packaging/linux/empaquetar.sh <carpeta-del-build> <versión> <carpeta-de-salida>
#
# La carpeta del build es la que tiene reqster y reqster-cli (por ejemplo
# target/release). Para el AppImage hace falta appimagetool: se toma de la
# variable APPIMAGETOOL o del PATH. Si no está, solo arma el .deb.
set -eu

build="$1"
version="${2#v}"
salida="$3"
raiz="$(cd "$(dirname "$0")/../.." && pwd)"
iconos="$raiz/crates/reqster-gpui/assets/icon"
id="dev.reqster.Reqster"
arq_deb="amd64"
arq_ai="x86_64"

mkdir -p "$salida"
salida="$(cd "$salida" && pwd)"
tmp="$(mktemp -d /tmp/reqster-paquete.XXXXXX)"
trap 'case "$tmp" in /tmp/reqster-paquete.*) rm -rf -- "$tmp";; esac' EXIT

# Copia binarios, ícono y acceso del menú dentro de un prefijo tipo /usr.
poner_archivos() {
  pre="$1"
  install -Dm755 "$build/reqster" "$pre/bin/reqster"
  install -Dm755 "$build/reqster-cli" "$pre/bin/reqster-cli"
  install -Dm644 "$raiz/packaging/linux/$id.desktop" "$pre/share/applications/$id.desktop"
  for t in 16 24 32 48 64 128 256 512; do
    install -Dm644 "$iconos/reqster-$t.png" "$pre/share/icons/hicolor/${t}x${t}/apps/$id.png"
  done
  install -Dm644 "$iconos/reqster.svg" "$pre/share/icons/hicolor/scalable/apps/$id.svg"
}

# --- .deb ---------------------------------------------------------------
deb="$tmp/deb"
poner_archivos "$deb/usr"
install -Dm644 "$raiz/README.md" "$deb/usr/share/doc/reqster/README.md"
tam="$(du -sk "$deb/usr" | cut -f1)"
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<EOF
Package: reqster
Version: $version
Section: devel
Priority: optional
Architecture: $arq_deb
Installed-Size: $tam
Depends: libc6 (>= 2.35), libxcb1, libxkbcommon0, libxkbcommon-x11-0, libfontconfig1, libvulkan1
Recommends: libwayland-client0, mesa-vulkan-drivers | vulkan-icd
Maintainer: pdf3rn <pdf3rn@users.noreply.github.com>
Homepage: https://github.com/pdf3rn/reqster
Description: Cliente de APIs de escritorio hecho en Rust
 Prueba APIs HTTP, GraphQL, WebSocket, SSE y gRPC con colecciones,
 entornos, historial, scripts y generación de código. Incluye la
 herramienta de terminal reqster-cli.
EOF
dpkg-deb --root-owner-group --build "$deb" "$salida/reqster_${version}_${arq_deb}.deb" >/dev/null
echo "Listo: $salida/reqster_${version}_${arq_deb}.deb"

# --- AppImage -----------------------------------------------------------
herramienta="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [ -z "$herramienta" ]; then
  echo "Sin appimagetool: no armo el AppImage."
  exit 0
fi
app="$tmp/Reqster.AppDir"
poner_archivos "$app/usr"
cp "$app/usr/share/applications/$id.desktop" "$app/$id.desktop"
cp "$iconos/reqster-256.png" "$app/$id.png"
ln -s "$id.png" "$app/.DirIcon"
cat > "$app/AppRun" <<'EOF'
#!/bin/sh
aqui="$(dirname "$(readlink -f "$0")")"
export XDG_DATA_DIRS="$aqui/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "$aqui/usr/bin/reqster" "$@"
EOF
chmod 755 "$app/AppRun"
if ! ARCH="$arq_ai" APPIMAGE_EXTRACT_AND_RUN=1 VERSION="$version" \
  "$herramienta" --no-appstream "$app" "$salida/Reqster-${version}-${arq_ai}.AppImage" >"$tmp/log" 2>&1; then
  cat "$tmp/log"
  echo "appimagetool falló"
  exit 1
fi
echo "Listo: $salida/Reqster-${version}-${arq_ai}.AppImage"
