#!/usr/bin/env bash
# Desinstalador de ivms-web (Linux, servicio de usuario).
#
#   ./uninstall.sh            conserva configuración y datos
#   ./uninstall.sh --purge    borra también la configuración de tu cuenta
set -euo pipefail

APP="ivms-web"
PREFIX="$HOME/.local/share/$APP"
CONF_DIR="$HOME/.config/$APP"
DATA_DIR="$HOME/.local/state/$APP"
UNIT="$HOME/.config/systemd/user/$APP.service"
DESKTOP="$HOME/.local/share/applications/$APP.desktop"
ICON_DIR="$HOME/.local/share/icons/hicolor"
PURGE=0
[ "${1:-}" = "--purge" ] && PURGE=1

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -ne 0 ] || die "ejecútalo como tu usuario normal, sin sudo: ./uninstall.sh"

say "Parando el servicio de usuario"
systemctl --user disable --now ivms-web.service 2>/dev/null || true
rm -f "$UNIT"
systemctl --user daemon-reload 2>/dev/null || true
systemctl --user reset-failed ivms-web.service 2>/dev/null || true

say "Borrando binarios, icono y acceso de escritorio"
rm -rf "$PREFIX"
rm -f "$DESKTOP" "$HOME/.local/bin/$APP" "$HOME/.local/bin/ivms"
rm -f "$ICON_DIR/256x256/apps/$APP.png" "$ICON_DIR/scalable/apps/$APP.svg"
command -v gtk-update-icon-cache >/dev/null 2>&1 &&
    gtk-update-icon-cache -q -t -f "$ICON_DIR" 2>/dev/null || true
command -v update-desktop-database >/dev/null 2>&1 &&
    update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true

if [ "$PURGE" -eq 1 ]; then
    say "Borrando configuración, credenciales y datos"
    rm -rf "$CONF_DIR" "$DATA_DIR"
else
    echo "Se conservan $CONF_DIR y $DATA_DIR."
    echo "Usa --purge para borrarlos, o reinstala para reutilizar las credenciales."
fi

if [ -f /etc/systemd/system/ivms-web.service ]; then
    echo
    echo "Aviso: sigue existiendo el servicio de sistema anterior en"
    echo "/etc/systemd/system/ivms-web.service (no se ha tocado)."
    echo "Quítalo con el desinstalador de la instalación anterior."
fi

say "ivms-web desinstalado"
