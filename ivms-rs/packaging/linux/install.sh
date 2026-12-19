#!/usr/bin/env bash
# Instalador de ivms-web para Linux: por usuario, como el de Windows.
#
# No usa sudo: instala en tu cuenta ($HOME), crea un servicio systemd
# de usuario (arranca al iniciar sesión, sin terminal) y deja su icono en
# el área de notificaciones. Pregunta los datos del NVR una sola vez. La
# contraseña se guarda cifrada con systemd-creds en ámbito de usuario o,
# si no está disponible, en un fichero 0600 en tu carpeta de configuración.
set -euo pipefail

APP="ivms-web"
PREFIX="$HOME/.local/share/$APP"
CONF_DIR="$HOME/.config/$APP"
DATA_DIR="$HOME/.local/state/$APP"
UNIT_DIR="$HOME/.config/systemd/user"
UNIT="$UNIT_DIR/$APP.service"
DESKTOP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

say()  { printf '\n\033[1m%s\033[0m\n' "$*"; }
warn() { printf '\033[33m%s\033[0m\n' "$*" >&2; }
die()  { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -ne 0 ] || die "ejecútalo como tu usuario normal, sin sudo: ./install.sh (instala en tu cuenta, como el de Windows)"
[ -f "$HERE/$APP" ] || die "no encuentro el binario '$APP' junto a este script"
[ -f "$HERE/go2rtc" ] || die "no encuentro 'go2rtc' junto a este script"
[ -f "$HERE/libonnxruntime.so" ] || die "no encuentro 'libonnxruntime.so' junto a este script"
[ -f "$HERE/assets/vision/yolox_nano.onnx" ] || die "no encuentro el modelo en assets/vision/yolox_nano.onnx"
command -v systemctl >/dev/null 2>&1 || die "se necesita systemd"

ini_get() {
    # ini_get <clave> <valor-por-defecto>
    local v=""
    if [ -f "$CONF_DIR/setup.ini" ]; then
        v="$(sed -n "s/^$1=//p" "$CONF_DIR/setup.ini" | head -n 1)"
    fi
    printf '%s' "${v:-$2}"
}

json_escape() {
    printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

valid_port() {
    case "$1" in
        ''|*[!0-9]*) return 1 ;;
    esac
    [ "$1" -ge 1 ] && [ "$1" -le 65535 ]
}

# Instalación anterior como servicio de sistema: no pueden convivir dos
# servicios en el mismo puerto. Se ofrece retirarla con sudo.
if [ -f /etc/systemd/system/ivms-web.service ]; then
    warn "Detectada una instalación anterior como servicio de sistema (/etc/systemd/system/ivms-web.service)."
    read -r -p "¿Pararla y quitarla para sustituirla por la de usuario? (s/N): " OLD
    case "${OLD,,}" in
        s|si|sí|y|yes)
            sudo systemctl disable --now ivms-web.service
            sudo rm -f /etc/systemd/system/ivms-web.service
            sudo systemctl daemon-reload
            sudo systemctl reset-failed ivms-web.service 2>/dev/null || true
            ;;
        *)
            die "cancelado: quita primero el servicio de sistema con el desinstalador anterior y vuelve a ejecutar este instalador"
            ;;
    esac
fi

say "ivms-web · instalación por usuario"
echo "Se pedirán los datos del NVR una sola vez."
echo "Sin sudo: todo queda en tu cuenta y arranca al iniciar sesión."

HOST="$(ini_get host 192.168.1.64)"
NVRPORT="$(ini_get port 80)"
NVRUSER="$(ini_get user admin)"
WEBPORT="$(ini_get webport 8099)"

read -r -p "IP o nombre del NVR [$HOST]: " v; HOST="${v:-$HOST}"
read -r -p "Puerto HTTP del NVR [$NVRPORT]: " v; NVRPORT="${v:-$NVRPORT}"
read -r -p "Usuario del NVR [$NVRUSER]: " v; NVRUSER="${v:-$NVRUSER}"
valid_port "$NVRPORT" || die "puerto HTTP no válido: $NVRPORT"

read -r -p "Puerto del dashboard [$WEBPORT]: " v; WEBPORT="${v:-$WEBPORT}"
valid_port "$WEBPORT" || die "puerto del dashboard no válido: $WEBPORT"

read -r -p "¿Permitir acceso desde la red local? (s/N): " LAN
LISTEN="127.0.0.1"
case "${LAN,,}" in
    s|si|sí|y|yes) LISTEN="0.0.0.0" ;;
esac

read -r -p "¿Debe seguir funcionando tras cerrar sesión? (s/N): " LINGER_ANS
LINGER=0
case "${LINGER_ANS,,}" in
    s|si|sí|y|yes) LINGER=1 ;;
esac

EXISTING_CRED=""
if [ -f "$CONF_DIR/ivms-web.cred" ]; then
    EXISTING_CRED="$CONF_DIR/ivms-web.cred"
elif [ -f "$CONF_DIR/password" ]; then
    EXISTING_CRED="$CONF_DIR/password"
fi

PASSWORD=""
if [ -n "$EXISTING_CRED" ]; then
    read -r -s -p "Contraseña del NVR (vacío = conservar la actual): " PASSWORD
    echo
else
    read -r -s -p "Contraseña del NVR: " PASSWORD
    echo
    [ -n "$PASSWORD" ] || die "la contraseña no puede estar vacía"
fi

# Contraseña del panel: protege el dashboard y es independiente de la del NVR.
PANEL=""
if [ -f "$CONF_DIR/auth.json" ]; then
    read -r -s -p "Contraseña del panel (vacío = conservar la actual): " PANEL
    echo
else
    read -r -s -p "Contraseña del panel (mín. 8 caracteres): " PANEL
    echo
    [ -n "$PANEL" ] || die "la contraseña del panel no puede estar vacía"
    if [ "${#PANEL}" -lt 8 ]; then
        die "la contraseña del panel debe tener al menos 8 caracteres"
    fi
fi

say "Instalando binarios e icono"
install -d -m 0755 "$PREFIX"
install -m 0755 "$HERE/$APP" "$PREFIX/$APP"
install -m 0755 "$HERE/go2rtc" "$PREFIX/go2rtc"
install -m 0755 "$HERE/libonnxruntime.so" "$PREFIX/libonnxruntime.so"
install -d -m 0755 "$PREFIX/assets/vision"
install -m 0644 "$HERE/assets/vision/yolox_nano.onnx" "$PREFIX/assets/vision/yolox_nano.onnx"

install -d -m 0755 "$HOME/.local/bin"
ln -sf "$PREFIX/$APP" "$HOME/.local/bin/$APP"
if [ -f "$HERE/ivms" ]; then
    install -m 0755 "$HERE/ivms" "$PREFIX/ivms"
    ln -sf "$PREFIX/ivms" "$HOME/.local/bin/ivms"
fi

# Icono del programa: acceso de escritorio y bandeja de notificaciones.
if [ -f "$HERE/ivms-web.png" ]; then
    install -d -m 0755 "$ICON_DIR/256x256/apps"
    install -m 0644 "$HERE/ivms-web.png" "$ICON_DIR/256x256/apps/$APP.png"
fi
if [ -f "$HERE/ivms-web.svg" ]; then
    install -d -m 0755 "$ICON_DIR/scalable/apps"
    install -m 0644 "$HERE/ivms-web.svg" "$ICON_DIR/scalable/apps/$APP.svg"
fi
command -v gtk-update-icon-cache >/dev/null 2>&1 &&
    gtk-update-icon-cache -q -t -f "$ICON_DIR" 2>/dev/null || true

install -d -m 0700 "$CONF_DIR"
install -d -m 0755 "$DATA_DIR"

say "Guardando la contraseña del panel"
if [ -n "$PANEL" ]; then
    if ! printf '%s' "$PANEL" | "$PREFIX/$APP" --set-panel-password --auth "$CONF_DIR/auth.json" >/dev/null; then
        die "no se pudo guardar la contraseña del panel (mínimo 8 caracteres)"
    fi
    echo "  guardada como hash Argon2id en $CONF_DIR/auth.json"
fi
unset PANEL
if [ -f "$CONF_DIR/auth.json" ]; then
    chmod 0600 "$CONF_DIR/auth.json"
fi

say "Guardando configuración"
cat > "$CONF_DIR/config.json" <<EOF
{
  "host": "$(json_escape "$HOST")",
  "port": $NVRPORT,
  "user": "$(json_escape "$NVRUSER")",
  "webPort": $WEBPORT,
  "listen": "$LISTEN",
  "noBrowser": true
}
EOF
chmod 0644 "$CONF_DIR/config.json"

cat > "$CONF_DIR/setup.ini" <<EOF
host=$HOST
port=$NVRPORT
user=$NVRUSER
webport=$WEBPORT
EOF
chmod 0644 "$CONF_DIR/setup.ini"

say "Guardando la contraseña cifrada"
CRED_LINE="Environment=IVMS_PASSWORD_FILE=$CONF_DIR/password"
if [ -n "$PASSWORD" ]; then
    rm -f "$CONF_DIR/ivms-web.cred" "$CONF_DIR/password"
    if command -v systemd-creds >/dev/null 2>&1 &&
       printf '%s' "$PASSWORD" | systemd-creds encrypt --user --name=ivms_password - "$CONF_DIR/ivms-web.cred" 2>/dev/null; then
        chmod 0600 "$CONF_DIR/ivms-web.cred"
        CRED_LINE="LoadCredentialEncrypted=ivms_password:$CONF_DIR/ivms-web.cred"$'\n'"Environment=IVMS_PASSWORD_FILE=%d/ivms_password"
        echo "  cifrada con systemd-creds (ámbito de usuario)"
    else
        ( umask 077; printf '%s\n' "$PASSWORD" > "$CONF_DIR/password" )
        chmod 0600 "$CONF_DIR/password"
        CRED_LINE="Environment=IVMS_PASSWORD_FILE=$CONF_DIR/password"
        warn "systemd-creds de usuario no disponible: contraseña en $CONF_DIR/password (0600, solo tú)"
    fi
elif [ -f "$CONF_DIR/ivms-web.cred" ]; then
    CRED_LINE="LoadCredentialEncrypted=ivms_password:$CONF_DIR/ivms-web.cred"$'\n'"Environment=IVMS_PASSWORD_FILE=%d/ivms_password"
fi
unset PASSWORD

say "Creando el servicio de usuario"
install -d -m 0755 "$UNIT_DIR"
cat > "$UNIT" <<EOF
[Unit]
Description=ivms-web · dashboard local para NVR Hikvision
Documentation=file://$PREFIX/LEEME.txt
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=$DATA_DIR
ExecStart="$PREFIX/$APP" --config "$CONF_DIR/config.json" --auth "$CONF_DIR/auth.json"
Restart=on-failure
RestartSec=5
NoNewPrivileges=yes
PrivateTmp=yes
$CRED_LINE

[Install]
WantedBy=default.target
EOF
chmod 0644 "$UNIT"

# Acceso en el menú de aplicaciones: arranca el servicio y abre el panel.
install -d -m 0755 "$DESKTOP_DIR"
cat > "$DESKTOP_DIR/$APP.desktop" <<EOF
[Desktop Entry]
Type=Application
Version=1.0
Name=ivms-web
Comment=Dashboard local para NVR Hikvision
Exec=/bin/sh -c "systemctl --user start ivms-web.service; xdg-open http://127.0.0.1:$WEBPORT/"
Icon=ivms-web
Terminal=false
Categories=Network;Utility;
EOF
chmod 0644 "$DESKTOP_DIR/$APP.desktop"
command -v update-desktop-database >/dev/null 2>&1 &&
    update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true

install -m 0644 "$HERE/LEEME.txt" "$PREFIX/LEEME.txt" 2>/dev/null || true
install -m 0644 "$HERE/LICENSE" "$PREFIX/LICENSE" 2>/dev/null || true
install -m 0644 "$HERE/CREDITS.md" "$PREFIX/CREDITS.md" 2>/dev/null || true
install -m 0644 "$HERE/LICENSE-go2rtc.txt" "$PREFIX/LICENSE-go2rtc.txt" 2>/dev/null || true
install -m 0644 "$HERE/LICENSE-YOLOX.txt" "$PREFIX/LICENSE-YOLOX.txt" 2>/dev/null || true
install -m 0644 "$HERE/LICENSE-onnxruntime.txt" "$PREFIX/LICENSE-onnxruntime.txt" 2>/dev/null || true

# Opcional: que siga tras cerrar sesión (el icono vuelve al entrar).
if [ "$LINGER" -eq 1 ]; then
    if [ "$(loginctl show-user "$USER" -p Linger --value 2>/dev/null || echo no)" = "yes" ]; then
        echo "linger ya estaba activado para $USER"
    elif loginctl enable-linger "$USER" 2>/dev/null; then
        echo "linger activado: seguirá funcionando tras cerrar sesión"
    else
        warn "no se pudo activar linger para $USER; funcionará mientras haya sesión iniciada"
    fi
fi

systemctl --user daemon-reload
systemctl --user enable --now ivms-web.service

say "Comprobando el servicio"
sleep 2
if systemctl --user is-active --quiet ivms-web.service; then
    if [ "$LISTEN" = "0.0.0.0" ]; then
        IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
        echo "ivms-web funcionando en http://${IP:-<IP-del-equipo>}:$WEBPORT/"
        echo "Permite los puertos $WEBPORT y $((WEBPORT + 1)) en el firewall."
        echo "El vídeo va por el relay autenticado del puerto $((WEBPORT + 1));"
        echo "go2rtc solo escucha en 127.0.0.1."
    else
        echo "ivms-web funcionando en http://127.0.0.1:$WEBPORT/"
        echo "Para acceder desde otro equipo, cambia \"listen\" a \"0.0.0.0\" en"
        echo "$CONF_DIR/config.json y reinicia: systemctl --user restart ivms-web"
    fi
    echo "Al iniciar sesión verás su icono en el área de notificaciones:"
    echo "un clic abre el panel; clic derecho → «Salir» lo detiene."
    echo "(En escritorios sin bandeja SNI no se verá el icono, pero el panel funciona igual.)"
    echo "Al abrirlo pedirá la contraseña del panel (independiente de la del NVR)."
    echo
    echo "Registro:  journalctl --user -u ivms-web -f"
    echo "Parar:     systemctl --user stop ivms-web"
else
    warn "el servicio no arrancó; últimas líneas del registro:"
    journalctl --user -u ivms-web -n 30 --no-pager || true
    exit 1
fi
