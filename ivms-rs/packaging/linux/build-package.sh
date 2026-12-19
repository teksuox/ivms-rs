#!/usr/bin/env bash
# Compila ivms e ivms-web en Linux y genera dist/linux/ivms-web-linux-amd64.tar.gz
#
#   ./packaging/linux/build-package.sh
#   GO2RTC_SRC=/ruta/go2rtc VISION_DIR=/ruta/vision ./packaging/linux/build-package.sh
#
# Requiere: cargo/rustc y gcc (ver README: build-essential, pkg-config,
# libssl-dev) y los ficheros externos de tools/go2rtc y tools/vision
# (yolox_nano.onnx, libonnxruntime.so y sus licencias).
set -euo pipefail

APP="ivms-web"
PKG="ivms-web-linux-amd64"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
ROOT="$(cd "$REPO/.." && pwd)"
OUT="$REPO/dist/linux"
GO2RTC="${GO2RTC_SRC:-$ROOT/tools/go2rtc/go2rtc_linux_amd64}"
GO2RTC_LICENSE="${GO2RTC_LICENSE:-$ROOT/tools/go2rtc/LICENSE}"
VISION_DIR="${VISION_DIR:-$ROOT/tools/vision}"
VISION_MODEL="${VISION_MODEL:-$VISION_DIR/yolox_nano.onnx}"
VISION_RUNTIME="${VISION_RUNTIME:-$VISION_DIR/libonnxruntime.so}"
YOLOX_LICENSE="${YOLOX_LICENSE:-$VISION_DIR/LICENSE-YOLOX.txt}"
ORT_LICENSE="${ORT_LICENSE:-$VISION_DIR/LICENSE-onnxruntime.txt}"

die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

command -v cargo >/dev/null 2>&1 || die "cargo no está en el PATH"
[ -f "$GO2RTC" ] || die "no encuentro go2rtc en $GO2RTC (usa GO2RTC_SRC)"
if [ ! -f "$GO2RTC_LICENSE" ] && [ -f "$ROOT/tools/go2rtc-src/LICENSE" ]; then
    GO2RTC_LICENSE="$ROOT/tools/go2rtc-src/LICENSE"
fi
[ -f "$GO2RTC_LICENSE" ] || die "no encuentro la licencia de go2rtc en $GO2RTC_LICENSE (usa GO2RTC_LICENSE)"
[ -f "$VISION_MODEL" ] || die "no encuentro el modelo en $VISION_MODEL (usa VISION_DIR o VISION_MODEL)"
[ -f "$VISION_RUNTIME" ] || die "no encuentro ONNX Runtime en $VISION_RUNTIME (usa VISION_DIR o VISION_RUNTIME)"
[ -f "$YOLOX_LICENSE" ] || die "no encuentro la licencia de YOLOX en $YOLOX_LICENSE"
[ -f "$ORT_LICENSE" ] || die "no encuentro la licencia de ONNX Runtime en $ORT_LICENSE"

echo "Compilando ivms e $APP (release)…"
cargo build --release --manifest-path "$REPO/Cargo.toml" --workspace

BIN="$REPO/target/release/$APP"
CLI="$REPO/target/release/ivms"
[ -x "$BIN" ] || die "compiló pero no encuentro $BIN"
[ -x "$CLI" ] || die "compilado pero no encuentro $CLI"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
STAGE="$WORK/$PKG"
mkdir -p "$STAGE"

install -m 0755 "$BIN" "$STAGE/$APP"
install -m 0755 "$CLI" "$STAGE/ivms"
install -m 0755 "$GO2RTC" "$STAGE/go2rtc"
install -m 0755 "$VISION_RUNTIME" "$STAGE/libonnxruntime.so"
install -d -m 0755 "$STAGE/assets/vision"
install -m 0644 "$VISION_MODEL" "$STAGE/assets/vision/yolox_nano.onnx"
install -m 0644 "$GO2RTC_LICENSE" "$STAGE/LICENSE-go2rtc.txt"
install -m 0644 "$YOLOX_LICENSE" "$STAGE/LICENSE-YOLOX.txt"
install -m 0644 "$ORT_LICENSE" "$STAGE/LICENSE-onnxruntime.txt"
install -m 0644 "$ROOT/LICENSE" "$STAGE/LICENSE"
install -m 0644 "$ROOT/CREDITS.md" "$STAGE/CREDITS.md"
install -m 0755 "$HERE/install.sh" "$STAGE/install.sh"
install -m 0755 "$HERE/uninstall.sh" "$STAGE/uninstall.sh"
install -m 0644 "$HERE/LEEME.txt" "$STAGE/LEEME.txt"
install -m 0644 "$REPO/ivms-web/src/assets/ivms-web.png" "$STAGE/ivms-web.png"
install -m 0644 "$REPO/ivms-web/src/assets/ivms-web.svg" "$STAGE/ivms-web.svg"

mkdir -p "$OUT"
TARBALL="$OUT/$PKG.tar.gz"
tar czf "$TARBALL" -C "$WORK" "$PKG"

echo
echo "Paquete listo: $TARBALL"
echo "Tamaño: $(du -h "$TARBALL" | cut -f1)"
sha256sum "$TARBALL"
