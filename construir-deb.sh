#!/usr/bin/env bash
# ──────────────────────────────────────────────────────────────────────
#  Arma el paquete .deb de YT Gallery dentro de Docker (Ubuntu 22.04).
#
#  Se compila en Ubuntu 22.04 a propósito: un programa hecho en una distribución
#  nueva puede no arrancar en una más vieja. Con esta base, el .deb sirve para
#  Ubuntu 22.04+, Debian 12+ y Linux Mint 21+ (64 bits).
#
#  Uso:   ./construir-deb.sh [CARPETA_DE_SALIDA]
#         (por defecto, la carpeta actual)
#
#  Resultado:  yt-gallery_amd64.deb
#  La primera vez tarda 15-25 minutos; las siguientes, pocos, porque Docker
#  guarda lo compilado en volúmenes (yt-gallery-target / -cargo / -rustup).
# ──────────────────────────────────────────────────────────────────────
set -euo pipefail

PROYECTO="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SALIDA="$(realpath -m "${1:-$PWD}")"
IMAGEN="ubuntu:22.04"

command -v docker >/dev/null 2>&1 || {
  echo "ERROR: hace falta Docker (sudo apt install docker.io, y agregarte al grupo docker)." >&2
  exit 1
}
docker info >/dev/null 2>&1 || {
  echo "ERROR: no puedo hablar con Docker. ¿Tu usuario está en el grupo docker?" >&2
  echo "       Probá con: sudo $0" >&2
  exit 1
}
[ -f "$PROYECTO/src-tauri/tauri.conf.json" ] || { echo "ERROR: $PROYECTO no parece el proyecto." >&2; exit 1; }
mkdir -p "$SALIDA"

echo "Proyecto: $PROYECTO"
echo "Salida:   $SALIDA"
echo "Imagen:   $IMAGEN"

docker run --rm \
  -v "$PROYECTO":/src:ro \
  -v "$SALIDA":/out \
  -v yt-gallery-target:/work/src-tauri/target \
  -v yt-gallery-cargo:/root/.cargo \
  -v yt-gallery-rustup:/root/.rustup \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
  -e DEBIAN_FRONTEND=noninteractive \
  "$IMAGEN" bash -euo pipefail -c '
    apt-get update -qq
    apt-get install -y -qq build-essential curl wget file pkg-config libssl-dev \
      libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libayatana-appindicator3-dev \
      librsvg2-dev ca-certificates >/dev/null

    if [ ! -x /root/.cargo/bin/cargo ]; then
      curl --proto "=https" --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
    fi
    . /root/.cargo/env
    if ! cargo tauri --version 2>/dev/null | grep -q "tauri-cli 2\."; then
      cargo install tauri-cli --version "^2" --locked
    fi

    # Copia de trabajo (sin la carpeta target del anfitrión).
    tar -C /src --exclude=./src-tauri/target --exclude=./node_modules -cf - . | tar -C /work -xf -
    cd /work
    cargo tauri build --bundles deb

    deb="$(ls src-tauri/target/release/bundle/deb/*.deb | head -n 1)"
    cp "$deb" /out/yt-gallery_amd64.deb
    chown "$HOST_UID:$HOST_GID" /out/yt-gallery_amd64.deb
    echo
    dpkg-deb -I /out/yt-gallery_amd64.deb | sed -n "1,20p"
  '

echo
echo "Listo: $SALIDA/yt-gallery_amd64.deb"
echo "Para instalarlo:  sudo apt install $SALIDA/yt-gallery_amd64.deb"
