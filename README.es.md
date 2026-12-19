# ivms-rs

[English](README.md) | [Español](README.es.md)

![ivms-rs: panel local para NVR/DVR Hikvision, Linux y Windows](docs/banner.svg)

[![Linux](https://img.shields.io/badge/Linux-servicio%20systemd-2f7d32?logo=linux&logoColor=white)](#funciona-en-linux-y-windows)
[![Windows](https://img.shields.io/badge/Windows-instalador-0078d4?logo=windows&logoColor=white)](#funciona-en-linux-y-windows)
[![Rust](https://img.shields.io/badge/Rust-stable-b7410e?logo=rust&logoColor=white)]
[![Licencia: MIT](https://img.shields.io/badge/licencia-MIT-yellow)](LICENSE)

**Licencia:** [MIT](LICENSE) — gratis y de código abierto, incluido uso
comercial. **Hecho con asistencia de IA** (consulta
[Créditos y aviso de IA](#créditos-y-aviso-de-ia)).

Cliente en Rust y panel web local para grabadores NVR/DVR compatibles con
Hikvision. Habla con el equipo mediante **ISAPI (HTTP + Digest)** y
**RTSP/RTP**, sin las bibliotecas propietarias HCNetSDK/PlayCtrl.

> Proyecto independiente de interoperabilidad, sin afiliación ni respaldo de
> Hikvision. No contiene binarios, SDK ni código fuente propietario de
> Hikvision. Se ofrece "tal cual", sin garantías; úsalo únicamente con equipos
> propios o para los que tengas autorización de acceso y cumple las leyes
> aplicables.

## Funciona en Linux y Windows

iVMS-4200 de Hikvision es un cliente de Windows y no funciona de forma nativa
en Linux. `ivms-web` está escrito en Rust y se distribuye para ambos sistemas:

- **Linux:** paquete con `install.sh` que crea un servicio de usuario de
  systemd, icono de bandeja y entrada de menú (sin root).
- **Windows:** instalador Inno Setup por usuario, con arranque automático
  opcional.

El panel es una interfaz web normal: ejecuta el servidor en la máquina que
llega al grabador y ábrelo desde cualquier navegador.

## Características

- **`ivms-core`** — cliente ISAPI con autenticación Digest RFC 2617/7616,
  modelos de dispositivo/canales/cámaras IP, generador de URLs RTSP, cliente
  RTSP/RTP H.264, demultiplexador MPEG-PS, remuxador a MP4 fragmentado y
  búsqueda de grabaciones del NVR.
- **CLI `ivms`** — subcomandos `info`, `channels`, `stream-url`, `ptz` y
  `probe` para diagnósticos rápidos y scripts.
- **`ivms-web`** — panel autohospedado con interfaz de una sola página embebida
  y sin compilación de frontend:
  - vídeo en vivo **MSE** mediante el sidecar
    [go2rtc](https://github.com/AlexxIT/go2rtc) (descargado al compilar/publicar;
    incluido en los paquetes de release), con miniaturas JPEG por ISAPI como
    respaldo;
  - muro de cámaras personalizable con diseños predefinidos y grilla a medida;
  - línea de tiempo de grabaciones con zoom de 24 h a 1 min, reproducción real
    **x1/x2/x4/x8** y **exportación a MP4** a velocidad 8×;
  - **detección de personas** en `/vision` con un modelo YOLOX-Nano ONNX
    (Apache-2.0) ejecutado en proceso mediante ONNX Runtime en Rust (`ort`,
    sin Python ni código Ultralytics/AGPL), analizando todas las cámaras con
    vídeo y dibujando las personas en cada captura;
  - **horario automático** (por día de la semana, con soporte de tramos que
    cruzan medianoche) que arranca y para la monitorización en el servidor
    aunque no haya ningún navegador abierto;
  - **avisos por Telegram** con capturas JPEG anotadas, agrupando en un mismo
    álbum las cámaras que detectan a la vez y respetando un enfriamiento; el
    token del bot se guarda cifrado aparte de `vision.json`;
  - contraseña propia del panel (Argon2id), cookie de sesión firmada,
    protección CSRF y límite de intentos de acceso;
  - escucha solo en loopback por defecto, con modo LAN/VPN opcional a través de
    un relay WebSocket autenticado;
  - página de configuración para credenciales del NVR, contraseña del panel,
    inicio automático y estado de acceso;
  - icono en el área de notificaciones sin ventana de consola e instaladores
    por usuario para Windows (Inno Setup) y Linux (servicio de usuario
    systemd).

## Estructura del repositorio

```text
.
├── .github/workflows/
│   └── release.yml            # pruebas, paquetes Windows/Linux y publicación de releases
├── isapi-endpoints.txt        # inventario de endpoints ISAPI recopilado en la investigación
├── README.md                  # documentación en inglés
├── README.es.md               # documentación en español
├── LICENSE                    # MIT
├── CREDITS.md                 # créditos, aviso de IA y avisos legales
└── ivms-rs/
    ├── Cargo.toml             # workspace
    ├── ivms-core/             # librería: ISAPI, Digest, modelos, RTSP/RTP, MP4/PS
    ├── ivms-cli/              # binario `ivms`
    ├── ivms-web/              # binario del panel + HTML/CSS/JS embebidos
    └── packaging/
        ├── windows/           # script de Inno Setup, build y LEEME
        └── linux/             # build-package.sh, install.sh, uninstall.sh
```

`ivms-web` incrusta `index.html`, `vision.html` y `login.html` con
`include_str!`; no hay npm, bundler ni servidor de estáticos aparte.

## Requisitos

- **Rust** estable y Cargo.
- **Compilación en Windows:** target `x86_64-pc-windows-gnu` y MinGW-w64
  (`gcc` y `windres` en `PATH`, o MinGW instalado en
  `%LOCALAPPDATA%\Programs\mingw64\bin`). El `.cargo/config.toml` del
  workspace usa `gcc` como enlazador.
- **Compilación en Linux:** `build-essential`, `pkg-config` y `libssl-dev`
  (para `reqwest`/`native-tls`).
- **go2rtc:** no se incluye en este repositorio. Descarga una versión para tu
  plataforma y colócala junto a su licencia (`LICENSE`) en:
  - Windows: `tools/go2rtc/go2rtc_windows_amd64.exe` y `tools/go2rtc/LICENSE`
  - Linux: `tools/go2rtc/go2rtc_linux_amd64` y `tools/go2rtc/LICENSE`

  El directorio `tools/` está ignorado por Git. `ivms-web` también acepta una
  ruta explícita con `IVMS_GO2RTC`, busca junto al ejecutable y en directorios
  padre, y por último en `PATH`. Sin go2rtc el panel sigue funcionando solo con
  miniaturas JPEG por ISAPI.
- **Modelo y runtime de visión (detección de personas):** no se incluyen en el
  repositorio. Los paquetes de release sí los incluyen; para compilar en local
  colócalos en:
  - Windows: `tools/vision/yolox_nano.onnx` y
    `tools/vision/onnxruntime.dll`
  - Linux: `tools/vision/yolox_nano.onnx` y
    `tools/vision/libonnxruntime.so`

  Coloca también sus licencias en `tools/vision/LICENSE-YOLOX.txt` y
  `tools/vision/LICENSE-onnxruntime.txt` (los scripts de instalación/empaquetado
  las incluyen). Orígenes usados por CI:
  - modelo: exportación oficial ONNX de YOLOX-Nano, release `0.1.1rc0` —
    <https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_nano.onnx>
    (Apache-2.0; licencia del `LICENSE` de esa etiqueta);
  - runtime: ONNX Runtime `1.31.1` (MIT) —
    <https://github.com/microsoft/onnxruntime/releases/tag/v1.31.1>
    (`onnxruntime-win-x64-1.31.1.zip` → `lib/onnxruntime.dll`; o
    `onnxruntime-linux-x64-1.31.1.tgz` → `lib/libonnxruntime.so.1.31.1`,
    copiado como `libonnxruntime.so`; la licencia es el `LICENSE` del archivo).

  `IVMS_VISION_MODEL` e `IVMS_VISION_RUNTIME` permiten indicar otras rutas. El
  runtime se carga dinámicamente; sin estos ficheros el resto del panel
  funciona, pero `/vision` no puede cargar el modelo.
- **Empaquetado:** Inno Setup 6 para el instalador de Windows.

## Compilar y probar

```bash
cd ivms-rs
cargo build --release
cargo test
```

Los binarios de release quedan en `ivms-rs/target/release/` (`ivms` e
`ivms-web`).

## Uso de la CLI

Pasa la contraseña del NVR por variable de entorno en lugar de la línea de
comandos, para que no aparezca en los argumentos del proceso:

```powershell
$env:IVMS_PASSWORD = "contraseña-del-nvr"
.\target\release\ivms.exe --host 192.168.1.64 --port 80 info
.\target\release\ivms.exe --host 192.168.1.64 --port 80 channels
.\target\release\ivms.exe --host 192.168.1.64 --port 80 stream-url 1 --stream main
.\target\release\ivms.exe --host 192.168.1.64 --port 80 stream-url 1 --with-credentials
.\target\release\ivms.exe --host 192.168.1.64 --port 80 ptz 1 --pan 0.5 --seconds 1
.\target\release\ivms.exe --host 192.168.1.64 --port 80 probe
```

```bash
export IVMS_PASSWORD='contraseña-del-nvr'
./target/release/ivms --host 192.168.1.64 --port 80 channels
./target/release/ivms --host 192.168.1.64 --port 80 stream-url 1 --stream main --style isapi
```

Notas:

- La CLI usa el puerto `8000` por defecto, mientras que `ivms-web` usa `80`.
  Utiliza el puerto HTTP que sirva ISAPI en tu equipo (en muchos DVR/NVR es
  `80`; el puerto `8000` es el de la SDK y no habla HTTP).
- Las cámaras IP conectadas al grabador (canales InputProxy) usan sus IDs de
  stream reales, por ejemplo `901`/`1001`, en lugar de `canal * 100 + n`.
- Tras varios inicios de sesión fallidos, el equipo puede bloquear la cuenta
  temporalmente. No reintentes en bucle.

## Panel web

Arráncalo desde el workspace con la contraseña en una variable de entorno:

```powershell
$env:IVMS_PASSWORD = "contraseña-del-nvr"
.\target\release\ivms-web.exe --host 192.168.1.64 --port 80 --web-port 8099 --no-browser
```

```bash
export IVMS_PASSWORD='contraseña-del-nvr'
./target/release/ivms-web --host 192.168.1.64 --port 80 --web-port 8099 --no-browser
```

Abre <http://127.0.0.1:8099/>. En el primer uso —salvo que el instalador ya
haya definido una— la página pide crear una contraseña del panel (mínimo 8
caracteres), independiente de la contraseña del NVR.

### Vistas

- **Cámaras** — rejilla de canales con vídeo MSE en vivo, miniaturas ISAPI como
  respaldo, indicadores EN LÍNEA/SIN VÍDEO/OFFLINE, ocultar/mostrar canales,
  reordenar arrastrando, copiar URL RTSP y capturar foto.
- **Muro** — muro de cámaras con diseños de **1, 2, 4, 6, 8, 9 y 10** casillas
  (incluidas las variantes horizontal y vertical de 2). Las casillas grandes
  usan el stream principal y las pequeñas el substream. Al pulsar una casilla
  pequeña se promueve a la grande; al pulsar una grande se abre el visor
  individual.
  - **A medida** abre un editor de grilla personalizada (1–4 filas × 1–4
    columnas) con asignación de cámaras por arrastre. El diseño se guarda en
    `localStorage`. Las grillas de hasta cuatro casillas usan el stream
    principal; las mayores, el substream.
  - Hay paginación cuando hay más cámaras que casillas.
- **Grabaciones** — línea de tiempo y lista de clips por canal y día:
  - la búsqueda usa `POST /ISAPI/ContentMgmt/search` con paginación;
  - la rueda del ratón hace zoom de 24 h a 1 min anclado al cursor; arrastrar
    desplaza la ventana; botones `-`, `+`, `24 h`, día anterior/siguiente;
  - velocidades x1/x2/x4/x8: el servidor inyecta la cabecera RTSP `Scale`
    mediante un proxy efímero en loopback y el navegador la acompaña con
    `video.playbackRate`;
  - **Guardar** exporta un intervalo a MP4 H.264 fragmentado sin audio. El
    servidor lee por RTSP con `Scale: 8`, une tramos de 180 s (el grabador
    corta las sesiones RTSP largas) y usa la descarga MPEG-PS por ISAPI como
    respaldo si RTSP no está disponible. Límites: 12 h por petición, dos
    exportaciones simultáneas, token de descarga válido 120 s y tres
    reproducciones simultáneas (las olvidadas caducan a las 6 h);
  - las horas se muestran tal como las devuelve el grabador (la `Z` final no se
    convierte a la zona horaria del navegador).
- **Configuración** (`/settings`) — cambia IP, puerto, usuario y contraseña del
  NVR (se prueba la conexión antes de guardar; la contraseña nunca vuelve al
  navegador), activa o desactiva el inicio automático, cambia la contraseña del
  panel y muestra el modo loopback/LAN y dónde se guardan los secretos.
- **Detección** (`/vision`) — detección de personas con YOLOX-Nano en todas las
  cámaras con vídeo, cajas y confianza sobre cada captura, aviso visual/sonoro
  cuando el número configurado de cámaras distintas (3 por defecto) ha detectado
  una persona, y los paneles de horario automático y Telegram descritos abajo.
- **Pantalla completa** — el botón de pantalla completa de Cámaras/Muro (o la
  tecla `F`) muestra solo las cámaras; se sale con `Esc`. El visor individual y
  el reproductor de grabaciones tienen su propio botón de pantalla completa.

### Vídeo en vivo y go2rtc

- `ivms-web` lanza `go2rtc` con una configuración efímera en el directorio
  temporal: puerto libre desde 1984, ruta base aleatoria y `origin: "*"`.
- go2rtc escucha **solo en `127.0.0.1`**. Los streams se registran en memoria,
  así que las credenciales del NVR nunca se escriben en el fichero de
  configuración de go2rtc.
- Cada canal tiene dos streams: `cam<id>` (substream, rejilla/casillas
  pequeñas) y `cam<id>h` (stream principal, casillas grandes y visor). Ambos
  apuntan a la misma fuente RTSP del grabador.
- El navegador usa MSE sobre un WebSocket en
  `ws://<host>:<puerto>/<token>/api/ws?src=cam<id>`.
- Con `--listen 0.0.0.0` (modo LAN/VPN), go2rtc sigue en loopback; el panel
  levanta un relay autenticado en el puerto web + 1 (8099 → 8100) que valida
  la cookie de sesión y solo reenvía `<base>/api/ws`.
- Para MSE hay que desactivar el **cifrado de transmisión/vídeo** en el
  grabador (Hikvision: Configuración → Red → Avanzado, o configuración remota
  de iVMS-4200). La autenticación sigue siendo obligatoria; sin credenciales no
  hay acceso a ISAPI ni a RTSP. Las miniaturas usan JPEG por ISAPI y no se ven
  afectadas por el cifrado del stream.

### Detección de personas, horario y Telegram

> **Estado de prueba:** la detección de personas es experimental (modo prueba)
> y todavía puede fallar, sobre todo con personas lejanas, parcialmente ocultas
> o con poca luz.

- **Cómo funciona la detección:** `ivms-web` descubre los canales del grabador
  que tienen vídeo, pide una captura JPEG por ISAPI a cada cámara en paralelo y
  ejecuta el modelo oficial YOLOX-Nano en local mediante ONNX Runtime en Rust.
  Solo se usa la clase `person` (confianza ≥ 0,40 por defecto, ajustable entre
  30 % y 90 % en `vision.json`/el panel **Detección**; NMS IoU 0,45). La página
  `/vision` consulta `/api/vision/state`, dibuja las cajas rojas sobre cada
  captura analizada y avisa (banner, sonido y mensaje de voz en español) cuando
  el número configurado de cámaras distintas ha detectado al menos una persona.
- **Horario automático:** `vision.json` guarda la ventana (`HH:MM`–`HH:MM`), los
  días de la semana (lunes–domingo) y si está activo. Un hilo del servidor
  (`ivms-vision-sched`) revisa cada 2 s y arranca o para la monitorización
  aunque no haya ningún navegador abierto. Funcionan los tramos que cruzan
  medianoche (p. ej. 22:00–06:00) y `inicio == fin` significa todo el día; si el
  horario está activo debe haber al menos un día marcado. Pulsar **Detener** a
  mano detiene la monitorización durante el resto de la ventana actual; volverá
  a arrancar en la siguiente entrada del horario.
- **Avisos por Telegram:**
  1. Crea un bot con [@BotFather](https://t.me/BotFather) (`/newbot`) y copia el
     token que te entregue.
  2. Envía `/start` a tu bot y obtén tu Chat ID numérico (por ejemplo con
     [@userinfobot](https://t.me/userinfobot); los grupos tienen ID negativo).
  3. Abre `/vision`, escribe el Chat ID, el enfriamiento y el token, activa los
     avisos y pulsa **Guardar Telegram**. El token solo viaja hasta tu panel
     local en loopback y se guarda aparte en `telegram.token` (DPAPI en
     Windows; fichero `0600` en Linux). Nunca se escribe en `vision.json`, no
     vuelve al navegador y no aparece en registros ni errores.
  4. Pulsa **Enviar prueba** para recibir una foto de prueba, o **Enviar
     capturas actuales** con el detector en marcha para recibir las capturas
     actuales de las cámaras que detectan personas, anotadas igual que un aviso
     real (marcadas como prueba). Con la
     monitorización en marcha, la primera detección de una persona en una cámara
     inicia un episodio; una ráfaga de ~3,5 s agrupa las cámaras que detectan a
     la vez en un único `sendPhoto` o `sendMediaGroup` (hasta 10 cámaras) con
     las cajas rojas dibujadas en cada JPEG y un pie con hora, cámaras y
     confianza. La misma cámara vuelve a avisar solo si lleva más de ~8 s sin
     detectar, y cada cámara respeta su propio enfriamiento (5–3600 s, 60 s por
     defecto). Se avisa de cualquier cámara que detecte, sin depender de la
     meta de 3 cámaras del panel.
- **Aviso de privacidad y legalidad:** la detección es local, pero activar
  Telegram sube capturas de las cámaras con personas a `api.telegram.org` (o a
  la base de Bot API propia configurada con `IVMS_TELEGRAM_API`). Informa a las
  personas donde sea exigible, protege el acceso al panel y al bot y cumple la
  normativa de privacidad, videovigilancia y protección de datos aplicable.

## Modelo de seguridad

- **Solo loopback por defecto:** el panel escucha en `127.0.0.1:8099`. Nadie de
  la LAN puede conectarse salvo que lo habilites expresamente con `--listen` o
  editando `config.json`.
- **Autenticación del panel:** solo son públicas `GET /login`,
  `GET /favicon.*`, `POST /api/login` y (mientras no exista contraseña)
  `POST /api/setup`. Todo lo demás exige una sesión válida. La cookie de sesión
  va firmada con HMAC-SHA256 (`v1.<caducidad>.<nonce>.<firma>`), es `HttpOnly`,
  `SameSite=Strict` y dura 30 días. `auth.json` guarda el hash Argon2id y el
  secreto de firma, nunca la contraseña.
- **CSRF y límite de intentos:** los `POST` que cambian estado exigen
  `X-Requested-With: ivms-web` y un `Origin` coherente. Tras 5 intentos
  fallidos por IP, la espera crece de 30 s hasta 15 min.
- **Manejo de contraseñas:** los instaladores nunca reciben la contraseña del
  NVR por línea de comandos y el panel nunca la devuelve al navegador. Se
  guarda cifrada con **DPAPI** de Windows (solo el usuario actual),
  **systemd-creds** (`--user`) o un fichero de respaldo `0600` en Linux. Las
  herramientas de consola la aceptan por `IVMS_PASSWORD`, `IVMS_PASSWORD_FILE`
  o comandos de configuración por stdin.
- **Cambiar la contraseña del panel** regenera el secreto de firma de sesiones,
  invalida las sesiones de otros navegadores y entrega una cookie nueva al
  navegador actual.
- **Sin TLS:** el panel habla HTTP sin cifrar. En loopback es suficiente; para
  LAN usa una VPN de confianza y para internet colócalo detrás de un proxy
  inverso con HTTPS (Caddy/nginx) o WireGuard/Tailscale. No expongas el puerto
  8099 directamente.
- **Token de Telegram y capturas:** el token del bot vive en `telegram.token`
  (DPAPI en Windows, permisos `0600` en Linux), separado de `vision.json`, y
  desde la interfaz solo se puede escribir, nunca leer; se redacta en errores
  de la API, estado y registros. Las capturas se generan en el servidor y solo
  se envían si activas los avisos. Igual que con la contraseña del NVR, alguien
  que ya controle tu cuenta del sistema podría leer el token descifrado o las
  imágenes de las cámaras.

## Configuración y ubicación de datos

Precedencia de la configuración no secreta: argumentos de línea de comandos /
variables de entorno > `config.json` (escrito por el instalador) > valores por
defecto (`host` obligatorio, puerto `80` en web, puerto web `8099`, usuario
`admin`, escucha en `127.0.0.1`).

Resolución de la contraseña en `ivms-web`: `--password` / `IVMS_PASSWORD` >
`IVMS_PASSWORD_FILE` > almacén cifrado (`credentials.dat` en Windows;
credencial de systemd o fichero `password` en Linux).

### Variables de entorno

| Variable | Uso |
|---|---|
| `IVMS_HOST` | IP o nombre del NVR |
| `IVMS_PORT` | Puerto HTTP del NVR (`8000` por defecto en CLI, `80` en web) |
| `IVMS_USER` | Usuario del NVR (por defecto `admin`) |
| `IVMS_PASSWORD` | Contraseña del NVR |
| `IVMS_PASSWORD_FILE` | Fichero con la contraseña del NVR (lo usa systemd) |
| `IVMS_CONFIG` | Ruta alternativa de `config.json` para `ivms-web` |
| `IVMS_AUTH` | Ruta alternativa de `auth.json` del panel |
| `IVMS_LISTEN` | Dirección de escucha del panel (por defecto `127.0.0.1`) |
| `IVMS_WEB_PORT` | Puerto del panel (por defecto `8099`) |
| `IVMS_NO_BROWSER` | No abrir el navegador automáticamente |
| `IVMS_GO2RTC` | Ruta explícita al binario de go2rtc |
| `IVMS_VISION_MODEL` | Ruta explícita a `yolox_nano.onnx` |
| `IVMS_VISION_RUNTIME` | Ruta explícita a `onnxruntime.dll` o `libonnxruntime.so` |
| `IVMS_VISION_AUTOSTART` | Ayuda de pruebas: `1` arranca la detección al inicio (ignora el horario) |
| `IVMS_TELEGRAM_API` | Sobrescribe la URL base de la Bot API de Telegram (servidor propio o pruebas locales) |

### Ubicación de ficheros

| Plataforma | Datos |
|---|---|
| Windows | `%LOCALAPPDATA%\Programs\ivms-web\` — binarios instalados, `onnxruntime.dll`, `assets\vision\yolox_nano.onnx`, go2rtc y textos de licencias de terceros |
| Windows | `%LOCALAPPDATA%\ivms-web\` — `config.json`, `credentials.dat`, `auth.json`, `setup.ini`, `ivms-web-state.json`, `vision.json`, `telegram.token`, `ivms-web.log` (rota a `.1` a los 5 MB) |
| Windows | `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\ivms-web.lnk` — inicio automático opcional |
| Linux | `~/.local/share/ivms-web/` — binarios, `go2rtc`, `libonnxruntime.so`, `assets/vision/yolox_nano.onnx`, licencias; `~/.local/share/applications/ivms-web.desktop` — entrada de menú |
| Linux | `~/.config/ivms-web/` — `config.json`, `auth.json`, `setup.ini`, `vision.json`, `telegram.token` (0600), `ivms-web.cred` o `password` (0600) |
| Linux | `~/.config/systemd/user/ivms-web.service`, `~/.local/state/ivms-web/` — servicio de usuario y estado de la interfaz |

## Instaladores por usuario

### Windows (sin administrador)

**Instalador precompilado:** descarga `ivms-web-setup-0.2.1.exe` (y su suma
`.sha256`) desde [GitHub Releases](https://github.com/teksuox/ivms-rs/releases),
ejecútalo y sigue el asistente. No requiere privilegios de administrador.
Incluye go2rtc, ONNX Runtime, el modelo YOLOX-Nano y sus textos de licencia.

Para generar el instalador tú mismo necesitas
`tools/go2rtc/go2rtc_windows_amd64.exe`, `tools/go2rtc/LICENSE`, los ficheros
de `tools/vision/` indicados en Requisitos e Inno Setup 6. Desde `ivms-rs/`:

```powershell
.\packaging\windows\build-installer.ps1
```

El script compila `ivms-web` en release y genera
`ivms-rs\dist\windows\ivms-web-setup-0.2.1.exe`. El asistente pide una sola vez
IP/puerto/usuario/contraseña del NVR, puerto del panel y contraseña del panel;
instala en `%LOCALAPPDATA%\Programs\ivms-web`, crea accesos directos, permite
activar el inicio automático e incluye desinstalador. La contraseña del NVR se
guarda cifrada con DPAPI para el usuario que instala.

También admite despliegue silencioso:

```powershell
.\ivms-web-setup-0.2.1.exe /VERYSILENT /NORESTART /HOST=192.168.1.64 `
  /NVRPORT=80 /USER=admin /WEBPORT=8099 `
  /PASSWORD_FILE=C:\temp\nvr.txt /PANEL_PASSWORD_FILE=C:\temp\panel.txt
```

`PASSWORD_FILE` y `PANEL_PASSWORD_FILE` permiten leer los secretos de ficheros
temporales en lugar de escribirlos a mano; el instalador los cifra/almacena
como hash y borra las copias temporales.

### Linux (servicio de usuario systemd, sin sudo)

**Paquete precompilado:** descarga `ivms-web-linux-amd64.tar.gz` (y su suma
`.sha256`) desde [GitHub Releases](https://github.com/teksuox/ivms-rs/releases),
descomprímelo y ejecuta `./install.sh`. El paquete incluye `ivms-web`, la CLI
`ivms`, `go2rtc`, ONNX Runtime, el modelo YOLOX-Nano, sus licencias y los
scripts de instalación y desinstalación.

Para generar el paquete tú mismo en Linux (o WSL), con
`tools/go2rtc/go2rtc_linux_amd64`, `tools/go2rtc/LICENSE` y los ficheros de
`tools/vision/` presentes:

```bash
cd ivms-rs
./packaging/linux/build-package.sh
tar xzf dist/linux/ivms-web-linux-amd64.tar.gz
cd ivms-web-linux-amd64
./install.sh
```

El instalador instala en tu directorio personal, configura
`~/.config/systemd/user/ivms-web.service`, crea la entrada de escritorio y el
icono de bandeja, y opcionalmente activa linger. Pide los datos del NVR y una
contraseña del panel. La contraseña del NVR se cifra con `systemd-creds` en
ámbito de usuario si está disponible; si no, se guarda en
`~/.config/ivms-web/password` con permisos `0600`.

```bash
systemctl --user status ivms-web
journalctl --user -u ivms-web -f
systemctl --user restart ivms-web
./uninstall.sh          # conserva configuración y datos
./uninstall.sh --purge  # borra también configuración, estado y secretos
```

Al subir una etiqueta que coincida con `v*` se ejecuta
`.github/workflows/release.yml`, que corre las pruebas, genera el instalador de
Windows y el paquete de Linux (con `ivms` e `ivms-web`) y adjunta el instalador,
el tarball y las sumas de verificación a la release de GitHub.

## Rutas HTTP

| Ruta | Autenticación | Uso |
|---|---|---|
| `GET /login` | Pública | Página de acceso (o creación inicial de contraseña) |
| `POST /api/login` | Pública | Valida la contraseña del panel y crea la cookie de sesión |
| `POST /api/setup` | Pública solo antes de configurar | Crea la contraseña inicial del panel |
| `POST /api/logout` | Sesión | Borra la cookie |
| `GET /` | Sesión | Interfaz embebida del panel |
| `GET /wall` | Sesión | Abre directamente la vista Muro |
| `GET /settings` | Sesión | Abre directamente la vista Configuración |
| `GET /vision` | Sesión | Interfaz de detección de personas, horario automático y avisos por Telegram |
| `GET /api/state` | Sesión | Equipo, canales, estado (caché 3 s) y datos de vídeo en vivo |
| `GET /api/snapshot?id=<stream>` | Sesión | Miniatura JPEG por ISAPI (caché 4 s) |
| `POST /api/config` | Sesión | Guarda cámaras ocultas, ocultado automático y orden |
| `GET /api/settings` | Sesión | Configuración no secreta y estado |
| `POST /api/settings/nvr` | Sesión | Prueba y aplica IP/puerto/usuario/contraseña del NVR |
| `POST /api/settings/panel` | Sesión | Cambia la contraseña del panel (exige la actual) |
| `POST /api/settings/autostart` | Sesión | Activa o desactiva el inicio automático |
| `GET /api/vision/state` | Sesión | Estado de detección, cajas/capturas por cámara, horario y estado de Telegram |
| `GET /api/vision/config` | Sesión | Configuración de horario, confianza de detección y Telegram (el token nunca se devuelve) |
| `POST /api/vision/schedule` | Sesión | Guarda activado, inicio/fin `HH:MM` y lista de días |
| `POST /api/vision/detection` | Sesión | Guarda `minConfidence` (0,30–0,90) para aceptar detecciones de persona |
| `POST /api/vision/telegram` | Sesión | Guarda Chat ID, enfriamiento, activado y opcionalmente el token |
| `POST /api/vision/telegram/test` | Sesión | Envía una foto de prueba a Telegram |
| `POST /api/vision/telegram/preview` | Sesión | Envía las capturas actuales anotadas de las cámaras que detectan personas |
| `POST /api/vision/start` | Sesión | Inicia la detección ahora (`required` cámaras distintas, 3 por defecto) |
| `POST /api/vision/stop` | Sesión | Detiene la detección ahora |
| `GET /api/vision/image?id=<camera>` | Sesión | Última captura JPEG analizada de una cámara |
| `GET /api/recordings?channel=&date=` | Sesión | Busca clips grabados de un día |
| `POST /api/playback` | Sesión | Inicia una reproducción temporal (`speed` 1/2/4/8) |
| `POST /api/playback/stop` | Sesión | Detiene y libera una reproducción |
| `POST /api/download/prepare` | Sesión | Valida canal/fecha/intervalo y emite un token de descarga MP4 de un solo uso |
| `GET /api/download?token=…` | Sesión | Sirve el MP4 generado |

Los `POST` deben incluir `X-Requested-With: ivms-web` y una cabecera `Origin`
coherente.

## Notas de compatibilidad

- Desarrollado contra grabadores DVR/NVR compatibles con Hikvision que exponen
  ISAPI sobre HTTP Digest y pistas RTSP; se admiten canales analógicos y
  canales IP InputProxy.
- El equipo puede devolver `size="0"` en algunas listas XML y publicar canales
  con claves distintas (`videoInputEnabled`/`resDesc`); el parser acepta esas
  variantes.
- Los canales InputProxy pueden no ofrecer instantánea por ISAPI (`400 Invalid
  XML Content`); en ese caso la interfaz usa directamente el vídeo RTSP.
- El vídeo es H.264 sin audio. La reproducción MSE requiere desactivar el
  cifrado de transmisión en el grabador; la reproducción de H.265 en el
  navegador no está implementada.
- Las horas de grabación usan el reloj del grabador (devueltas con una `Z`
  literal) sin conversión de zona horaria.
- El grabador corta las sesiones RTSP largas tras unos 200 s de contenido; la
  exportación MP4 lo evita con tramos de 180 s y un watchdog de 15 s sin
  paquetes, con la descarga MPEG-PS como respaldo cuando hace falta.

## Créditos y aviso de IA

- **Autor y responsable:** Teksuox ([@teksuox](https://github.com/teksuox)).
- **Hecho con IA:** el código y la documentación se crearon con asistencia de
  IA (agente de programación OpenCode, modelo DeepSeek V4.1 Flash), bajo la
  dirección y revisión del autor. El contenido generado por IA puede contener
  errores; revísalo antes de confiar en él.
- **go2rtc:** sidecar opcional de vídeo en vivo de AlexxIT y colaboradores, con
  licencia MIT. No se incluye en el repositorio fuente; los paquetes de release
  sí lo incluyen junto con su texto de licencia (`LICENSE-go2rtc.txt`).
- **YOLOX:** la detección de personas usa el modelo oficial YOLOX-Nano ONNX de
  [Megvii-BaseDetection/YOLOX](https://github.com/Megvii-BaseDetection/YOLOX),
  con licencia Apache-2.0. Los paquetes de release incluyen el modelo con
  `LICENSE-YOLOX.txt`.
- **ONNX Runtime:** runtime de inferencia de Microsoft, con licencia MIT,
  cargado dinámicamente (`onnxruntime.dll`/`libonnxruntime.so`); los paquetes de
  release lo incluyen junto con `LICENSE-onnxruntime.txt`.
- **Telegram:** los avisos opcionales usan la Bot API de Telegram; este
  proyecto es independiente y no está afiliado ni respaldado por Telegram.
- **Dependencias de Rust:** consulta [`ivms-rs/Cargo.lock`](ivms-rs/Cargo.lock);
  cada crate conserva su propia licencia (incluidos `ort`, `image` y `chrono`
  para la visión).
- **Marcas:** Hikvision, iVMS-4200 y otros nombres de productos son marcas de
  sus respectivos propietarios. Este proyecto es independiente y no está
  afiliado, respaldado ni patrocinado por Hikvision. Aquí no se distribuyen
  binarios, SDK ni código fuente propietario de Hikvision; los nombres de
  endpoints ISAPI se usan solo para interoperabilidad.

Eres responsable de cumplir las leyes aplicables, la normativa de privacidad y
las condiciones de los equipos al usar el software. Consulta [CREDITS.md](CREDITS.md)
para los avisos y descargos completos. Esto no constituye asesoramiento
jurídico.

## Licencia

[MIT](LICENSE) — gratis y de código abierto, incluido el uso comercial. Puedes
usar, copiar, modificar y distribuir el software siempre que conserves el aviso
de copyright y permiso de [LICENSE](LICENSE). El software se ofrece "tal cual",
sin garantías ni responsabilidad, según la licencia.

go2rtc es un proyecto independiente con su propia licencia MIT. YOLOX y su
modelo tienen licencia Apache-2.0, y ONNX Runtime tiene licencia MIT. Cuando se
distribuyen dentro de un paquete de release van acompañados de sus textos de
licencia; el resto de componentes de terceros conservan sus respectivas
licencias. Consulta [CREDITS.md](CREDITS.md) para créditos, aviso de IA, marcas
y avisos legales.
