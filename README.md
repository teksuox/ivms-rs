# ivms-rs

[English](README.md) | [Español](README.es.md)

![ivms-rs: panel local para NVR/DVR Hikvision, Linux y Windows](docs/banner.svg)

[![Linux](https://img.shields.io/badge/Linux-systemd%20user%20service-2f7d32?logo=linux&logoColor=white)](#runs-on-linux-and-windows)
[![Windows](https://img.shields.io/badge/Windows-per--user%20installer-0078d4?logo=windows&logoColor=white)](#runs-on-linux-and-windows)
[![Rust](https://img.shields.io/badge/Rust-stable-b7410e?logo=rust&logoColor=white)]
[![License: MIT](https://img.shields.io/badge/license-MIT-yellow)](LICENSE)

**License:** [MIT](LICENSE) — free and open source, including commercial use.
**Made with AI assistance** (see
[Credits and AI disclosure](#credits-and-ai-disclosure)).

Rust client and local web dashboard for Hikvision-compatible NVR/DVR devices.
It talks to the recorder over **ISAPI (HTTP + Digest)** and **RTSP/RTP**,
without the proprietary HCNetSDK/PlayCtrl libraries.

> Independent interoperability project, not affiliated with or endorsed by
> Hikvision. Contains no Hikvision binaries, SDKs, or proprietary source code.
> Provided "as is", without warranty; use only on equipment you own or are
> authorized to access, and comply with applicable laws.

## Runs on Linux and Windows

Hikvision's iVMS-4200 is a Windows client and does not run natively on Linux.
`ivms-web` is written in Rust and is distributed for both systems:

- **Linux:** tarball with a per-user `install.sh` that sets up a systemd user
  service, tray icon, and desktop entry (no root needed).
- **Windows:** per-user Inno Setup installer with optional autostart.

The dashboard is a normal web UI: run the server on the machine that reaches
the recorder and open it from any browser.

## Features

- **`ivms-core`** — ISAPI client with RFC 2617/7616 Digest authentication,
  device/channel/IP-camera models, RTSP URL builders, RTSP/RTP H.264 client,
  MPEG-PS demuxer, fragmented MP4 muxer, and NVR recording search.
- **`ivms` CLI** — `info`, `channels`, `stream-url`, `ptz`, and `probe`
  subcommands for quick diagnostics and scripting.
- **`ivms-web`** — self-hosted dashboard with an embedded single-page UI and
  no frontend build step:
  - live **MSE** video through a [go2rtc](https://github.com/AlexxIT/go2rtc)
    sidecar (downloaded at build/release time), with ISAPI JPEG snapshots as
    fallback;
  - customizable camera wall with preset layouts and a custom grid;
  - recordings timeline with zoom from 24 h down to 1 min, real **x1/x2/x4/x8**
    playback, and **MP4 export** at 8× speed;
  - **person detection** at `/vision` with a YOLOX-Nano ONNX model
    (Apache-2.0) running in-process through ONNX Runtime in Rust (`ort`, no
    Python and no Ultralytics/AGPL code), analyzing every working camera and
    drawing persons on each snapshot;
  - **automatic schedule** (per weekday, overnight windows supported) that
    starts and stops monitoring server-side even with no browser open;
  - **Telegram alerts** with annotated JPEG screenshots, grouping cameras
    that detect at the same time into one album and honoring a cooldown; the
    bot token is stored encrypted separately from `vision.json`;
  - own dashboard password (Argon2id), signed session cookie, CSRF checks,
    and login throttling;
  - loopback-only by default, with optional LAN/VPN mode through an
    authenticated WebSocket relay;
  - settings page for NVR credentials, panel password, autostart, and access
    status;
  - tray icon without a console window, plus per-user installers for Windows
    (Inno Setup) and Linux (systemd user service).

## Repository layout

```text
.
├── .github/workflows/
│   └── release.yml            # tests, builds Windows/Linux packages, publishes releases
├── isapi-endpoints.txt        # ISAPI endpoint inventory gathered during research
├── README.md                  # English documentation
├── README.es.md               # Spanish documentation
├── LICENSE                    # MIT
├── CREDITS.md                 # Credits, AI disclosure, and legal notices
└── ivms-rs/
    ├── Cargo.toml             # workspace
    ├── ivms-core/             # library: ISAPI, Digest, models, RTSP/RTP, MP4/PS
    ├── ivms-cli/              # `ivms` binary
    ├── ivms-web/              # dashboard binary + embedded HTML/CSS/JS
    └── packaging/
        ├── windows/           # Inno Setup script, build script, readme
        └── linux/             # build-package.sh, install.sh, uninstall.sh
```

`ivms-web` embeds `index.html`, `vision.html`, and `login.html` with
`include_str!`; there is no npm, bundler, or separate static server.

## Requirements

- **Rust** stable toolchain and Cargo.
- **Windows builds:** target `x86_64-pc-windows-gnu` and MinGW-w64 (`gcc` and
  `windres` available in `PATH`, or MinGW installed under
  `%LOCALAPPDATA%\Programs\mingw64\bin`). The workspace `.cargo/config.toml`
  selects `gcc` as the linker.
- **Linux builds:** `build-essential`, `pkg-config`, and `libssl-dev` (for
  `reqwest`/`native-tls`).
- **go2rtc:** not committed to this repository. Download a release for your
  platform and place it together with its license (`LICENSE`) at:
  - Windows: `tools/go2rtc/go2rtc_windows_amd64.exe` and `tools/go2rtc/LICENSE`
  - Linux: `tools/go2rtc/go2rtc_linux_amd64` and `tools/go2rtc/LICENSE`

  The `tools/` directory is ignored by Git. `ivms-web` also accepts an explicit
  path through `IVMS_GO2RTC`, looks next to the executable and in parent
  directories, and finally checks `PATH`. Without go2rtc, the dashboard still
  works with ISAPI JPEG snapshots only.
- **Vision model and runtime (person detection):** not committed to the
  repository. Release packages include them; for a local build place them at:
  - Windows: `tools/vision/yolox_nano.onnx` and
    `tools/vision/onnxruntime.dll`
  - Linux: `tools/vision/yolox_nano.onnx` and
    `tools/vision/libonnxruntime.so`

  Also place their license texts at `tools/vision/LICENSE-YOLOX.txt` and
  `tools/vision/LICENSE-onnxruntime.txt` (the installer/package scripts bundle
  them). Sources used by CI:
  - model: official YOLOX-Nano ONNX export, release `0.1.1rc0` —
    <https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_nano.onnx>
    (Apache-2.0; license from that tag's `LICENSE`);
  - runtime: ONNX Runtime `1.31.1` (MIT) —
    <https://github.com/microsoft/onnxruntime/releases/tag/v1.31.1>
    (`onnxruntime-win-x64-1.31.1.zip` → `lib/onnxruntime.dll`; or
    `onnxruntime-linux-x64-1.31.1.tgz` → `lib/libonnxruntime.so.1.31.1`,
    copied as `libonnxruntime.so`; license is the archive's `LICENSE`).

  `IVMS_VISION_MODEL` and `IVMS_VISION_RUNTIME` override the model/runtime
  paths. The runtime is loaded dynamically; without these files the rest of
  the dashboard still works, but `/vision` cannot load the model.
- **Packaging extras:** Inno Setup 6 for the Windows installer.

## Build and test

```bash
cd ivms-rs
cargo build --release
cargo test
```

Release binaries are written to `ivms-rs/target/release/` (`ivms` and
`ivms-web`).

## CLI usage

Pass the NVR password through an environment variable instead of the command
line, so it does not appear in process arguments:

```powershell
$env:IVMS_PASSWORD = "your-nvr-password"
.\target\release\ivms.exe --host 192.168.1.64 --port 80 info
.\target\release\ivms.exe --host 192.168.1.64 --port 80 channels
.\target\release\ivms.exe --host 192.168.1.64 --port 80 stream-url 1 --stream main
.\target\release\ivms.exe --host 192.168.1.64 --port 80 stream-url 1 --with-credentials
.\target\release\ivms.exe --host 192.168.1.64 --port 80 ptz 1 --pan 0.5 --seconds 1
.\target\release\ivms.exe --host 192.168.1.64 --port 80 probe
```

```bash
export IVMS_PASSWORD='your-nvr-password'
./target/release/ivms --host 192.168.1.64 --port 80 channels
./target/release/ivms --host 192.168.1.64 --port 80 stream-url 1 --stream main --style isapi
```

Notes:

- The CLI defaults to port `8000`, while `ivms-web` defaults to port `80`.
  Use whichever HTTP port serves ISAPI on your device (often `80` on DVR/NVR
  units; port `8000` is the SDK port and does not speak HTTP).
- IP cameras connected through the recorder (InputProxy channels) use their
  real stream IDs, e.g. `901`/`1001`, rather than `channel * 100 + n`.
- After repeated failed logins, the device may lock the account for a while.
  Do not retry in a loop.

## Web dashboard

Start it from the workspace with a password supplied by environment variable:

```powershell
$env:IVMS_PASSWORD = "your-nvr-password"
.\target\release\ivms-web.exe --host 192.168.1.64 --port 80 --web-port 8099 --no-browser
```

```bash
export IVMS_PASSWORD='your-nvr-password'
./target/release/ivms-web --host 192.168.1.64 --port 80 --web-port 8099 --no-browser
```

Open <http://127.0.0.1:8099/>. On first use — unless a password was set by the
installer — the page asks you to create a dashboard password (minimum 8
characters), independent from the NVR password.

### Views

- **Cámaras** — channel grid with live MSE video, ISAPI snapshots as fallback,
  online/offline badges, hide/show channels, reorder by drag and drop, copy RTSP
  URL, and photo capture.
- **Muro** — camera wall with layouts for **1, 2, 4, 6, 8, 9, and 10** tiles
  (including horizontal and vertical 2-tile variants). Large tiles use the main
  stream; small tiles use the substream. Clicking a small tile promotes it to
  the large slot; clicking a large tile opens the single-camera viewer.
  - **A medida** opens a custom grid editor (1–4 rows × 1–4 columns) with
    drag-and-drop camera assignment. Layout choices are stored in
    `localStorage`. Grids of up to four tiles use the main stream; larger grids
    use the substream.
  - Pagination appears when there are more cameras than slots.
- **Grabaciones** — per-channel, per-day timeline and clip list:
  - search uses `POST /ISAPI/ContentMgmt/search` with pagination;
  - mouse-wheel zoom spans 24 h to 1 min, anchored under the cursor; drag to
    pan; buttons `-`, `+`, `24 h`, previous/next day;
  - playback speeds x1/x2/x4/x8: the server injects the RTSP `Scale` header via
    an ephemeral loopback proxy, and the browser matches it with
    `video.playbackRate`;
  - **Guardar** exports an interval to fragmented H.264 MP4 (no audio). The
    server reads RTSP at `Scale: 8`, stitches 180-second chunks (the recorder
    closes long RTSP sessions), and falls back to ISAPI MPEG-PS download if
    RTSP is unavailable. Limits: 12 h per request, two concurrent exports,
    download token valid for 120 s, playback limited to three simultaneous
    sessions (stale ones expire after 6 h);
  - timestamps are displayed as the recorder's local time (the trailing `Z`
    returned by the NVR is not converted to the browser timezone).
- **Configuración** (`/settings`) — change NVR host, port, user, and password
  (connection is tested before saving; password fields are never returned to
  the browser), toggle autostart, change the dashboard password, and inspect
  loopback/LAN mode and secret-storage status.
- **Detección** (`/vision`) — YOLOX-Nano person detection on every camera with
  video, bounding boxes and confidence on each snapshot, a loud visual/audio
  alert when the configured number of distinct cameras (default 3) have
  detected a person, plus the automatic schedule and Telegram panels described
  below.
- **Pantalla completa** — the fullscreen button in Cámaras/Muro (or the `F`
  key) shows only the cameras; `Esc` exits. The single-camera viewer and
  recordings player also have their own fullscreen button.

### Live video and go2rtc

- `ivms-web` launches `go2rtc` with an ephemeral config in the temp directory:
  free port starting at 1984, random URL base path, and `origin: "*"`.
- go2rtc listens **only on `127.0.0.1`**. Streams are registered in memory, so
  NVR credentials are never written to the go2rtc config file.
- Each channel has two streams: `cam<id>` (substream, grid/small tiles) and
  `cam<id>h` (main stream, large tiles and viewer). Both map to the same
  recorder RTSP source.
- The browser uses MSE over a WebSocket at
  `ws://<host>:<port>/<token>/api/ws?src=cam<id>`.
- With `--listen 0.0.0.0` (LAN/VPN mode), go2rtc still binds loopback; the
  dashboard starts an authenticated relay on the web port + 1 (8099 → 8100)
  that validates the session cookie and only forwards `<base>/api/ws`.
- For MSE, disable **video/stream encryption** on the recorder (Hikvision:
  Configuration → Network → Advanced, or remote configuration in iVMS-4200).
  Authentication remains required; without credentials there is no ISAPI or
  RTSP access. Snapshots use ISAPI JPEG and are not affected by video stream
  encryption.

### Person detection, schedule, and Telegram alerts

> **Test status:** person detection is experimental (test mode) and may still
> fail, especially with distant, partially hidden people or in low light.

- **How detection works:** `ivms-web` discovers the recorder channels that
  have video, fetches an ISAPI JPEG snapshot per camera in parallel, and runs
  the official YOLOX-Nano model locally through ONNX Runtime in Rust. Only the
  `person` class is used (confidence ≥ 0.40 by default, adjustable from 30 % to
  90 % in `vision.json`/the **Detección** panel; NMS IoU 0.45). The `/vision` page
  polls `/api/vision/state`, draws the red boxes over each analyzed snapshot,
  and alerts (banner, sound, and Spanish voice message) when the configured
  number of distinct cameras has detected at least one person.
- **Automatic schedule:** `vision.json` stores the window (`HH:MM`–`HH:MM`),
  weekday checkboxes (Monday–Sunday), and an enabled flag. A server thread
  (`ivms-vision-sched`) checks every 2 s and starts/stops monitoring even when
  no browser is open. Overnight windows such as 22:00–06:00 work, and
  `start == end` means all day; at least one weekday must be selected when the
  schedule is enabled. Pressing **Detener** manually stops monitoring for the
  rest of the current window; it resumes again at the next scheduled entry.
- **Telegram alerts:**
  1. Create a bot with [@BotFather](https://t.me/BotFather) (`/newbot`) and
     copy the token it gives you.
  2. Send `/start` to your bot, then get your numeric Chat ID (for example
     from [@userinfobot](https://t.me/userinfobot); group chat IDs are
     negative).
  3. Open `/vision`, enter the Chat ID, cooldown, and bot token, enable alerts,
     and click **Guardar Telegram**. The token is sent only to your local
     loopback dashboard and stored separately in `telegram.token` (DPAPI on
     Windows; `0600` file on Linux). It is never written to `vision.json`,
     returned to the browser, or included in logs/errors.
  4. Click **Enviar prueba** to receive a test photo, or **Enviar capturas
     actuales** while the detector is running to receive the current snapshots
     of the cameras detecting people, annotated exactly like a real alert
     (marked as a test). With monitoring running,
     the first person detection on a camera starts an episode; a ~3.5 s burst
     groups all cameras detecting at the same time into one `sendPhoto` or
     `sendMediaGroup` (up to 10 cameras) with red boxes drawn on each JPEG and
     a caption with time, cameras, and confidence. The same camera sends again
     only after being clear for more than ~8 s, and each camera respects its
     own cooldown (5–3600 s, default 60 s), so a different camera can alert
     immediately. Alerts are sent for any detected
     camera, independently of the dashboard's 3-camera test goal.
- **Privacy and legal notice:** detection runs locally, but enabling Telegram
  uploads camera screenshots containing people to `api.telegram.org` (or to a
  self-hosted Bot API base set with `IVMS_TELEGRAM_API`). Inform people where
  required, protect access to the panel and bot, and comply with privacy,
  surveillance, and data-protection laws in your jurisdiction.

## Security model

- **Loopback by default:** the dashboard listens on `127.0.0.1:8099`. Nobody
  on the LAN can connect unless you explicitly opt in with `--listen` or change
  `config.json`.
- **Dashboard authentication:** only `GET /login`,
  `GET /favicon.*`, `POST /api/login`, and (until a password exists)
  `POST /api/setup` are public. Everything else requires a valid session.
  Session cookies are HMAC-SHA256 signed (`v1.<expiry>.<nonce>.<signature>`),
  `HttpOnly`, `SameSite=Strict`, and valid for 30 days. `auth.json` stores the
  Argon2id hash and signing secret, never the password.
- **CSRF and throttling:** state-changing `POST` requests require
  `X-Requested-With: ivms-web` and a matching `Origin`. After 5 failed login
  attempts per IP, backoff grows from 30 s up to 15 min.
- **Password handling:** the NVR password is never accepted on a command line
  by the installers and never sent back to the browser. It is stored encrypted
  with Windows **DPAPI** (current user only), **systemd-creds** (`--user`), or
  a `0600` fallback file on Linux. CLI tools accept it via `IVMS_PASSWORD`,
  `IVMS_PASSWORD_FILE`, or stdin-based setup commands.
- **Changing the dashboard password** regenerates the session-signing secret,
  invalidating sessions in other browsers; the current browser receives a new
  cookie.
- **No TLS:** the dashboard speaks plain HTTP. Loopback is fine; for LAN use a
  trusted VPN, and for the internet put it behind an HTTPS reverse proxy
  (Caddy/nginx) or WireGuard/Tailscale. Do not expose port 8099 directly.
- **Telegram token and snapshots:** the bot token lives in `telegram.token`
  (DPAPI on Windows, mode `0600` on Linux), separate from `vision.json`, and is
  write-only from the UI, redacted from API errors, state, and logs. Telegram
  screenshots are generated server-side and sent only when alerts are enabled.
  As with the NVR password, an attacker who already controls your OS account
  could read the decrypted token or camera images.

## Configuration and data locations

Precedence for non-secret settings: CLI flags / environment variables >
`config.json` (written by the installer) > built-in defaults (`host` required,
port `80` for web, `8099` web port, user `admin`, listen `127.0.0.1`).

Password resolution for `ivms-web`: `--password` / `IVMS_PASSWORD` >
`IVMS_PASSWORD_FILE` > encrypted credential store (`credentials.dat` on
Windows; systemd credential or `password` file on Linux).

### Environment variables

| Variable | Purpose |
|---|---|
| `IVMS_HOST` | NVR IP address or hostname |
| `IVMS_PORT` | NVR HTTP port (`8000` default in CLI, `80` in web) |
| `IVMS_USER` | NVR username (default `admin`) |
| `IVMS_PASSWORD` | NVR password |
| `IVMS_PASSWORD_FILE` | File containing the NVR password (used by systemd) |
| `IVMS_CONFIG` | Alternative `config.json` path for `ivms-web` |
| `IVMS_AUTH` | Alternative `auth.json` path for the panel |
| `IVMS_LISTEN` | Dashboard bind address (default `127.0.0.1`) |
| `IVMS_WEB_PORT` | Dashboard port (default `8099`) |
| `IVMS_NO_BROWSER` | Do not open the browser automatically |
| `IVMS_GO2RTC` | Explicit path to the go2rtc binary |
| `IVMS_VISION_MODEL` | Explicit path to `yolox_nano.onnx` |
| `IVMS_VISION_RUNTIME` | Explicit path to `onnxruntime.dll` or `libonnxruntime.so` |
| `IVMS_VISION_AUTOSTART` | Test helper: `1` starts detection immediately at boot (ignores the schedule) |
| `IVMS_TELEGRAM_API` | Override the Telegram Bot API base URL (self-hosted Bot API server or local tests) |

### File locations

| Platform | Data |
|---|---|
| Windows | `%LOCALAPPDATA%\Programs\ivms-web\` — installed binaries, `onnxruntime.dll`, `assets\vision\yolox_nano.onnx`, go2rtc, and third-party license texts |
| Windows | `%LOCALAPPDATA%\ivms-web\` — `config.json`, `credentials.dat`, `auth.json`, `setup.ini`, `ivms-web-state.json`, `vision.json`, `telegram.token`, `ivms-web.log` (rotates to `.1` at 5 MB) |
| Windows | `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\ivms-web.lnk` — optional autostart |
| Linux | `~/.local/share/ivms-web/` — binaries, `go2rtc`, `libonnxruntime.so`, `assets/vision/yolox_nano.onnx`, license texts; `~/.local/share/applications/ivms-web.desktop` — menu entry |
| Linux | `~/.config/ivms-web/` — `config.json`, `auth.json`, `setup.ini`, `vision.json`, `telegram.token` (0600), `ivms-web.cred` or `password` (0600) |
| Linux | `~/.config/systemd/user/ivms-web.service`, `~/.local/state/ivms-web/` — user service and UI state |

## Per-user installers

### Windows (no administrator required)

**Prebuilt installer:** download `ivms-web-setup-0.2.1.exe` (and its `.sha256`
checksum) from [GitHub Releases](https://github.com/teksuox/ivms-rs/releases),
run it, and follow the wizard. It does not require administrator privileges.
It bundles go2rtc, ONNX Runtime, the YOLOX-Nano model, and their license texts.

To build the installer yourself, you need
`tools/go2rtc/go2rtc_windows_amd64.exe`, `tools/go2rtc/LICENSE`, the
`tools/vision/` files listed under Requirements, and Inno Setup 6. From
`ivms-rs/`

```powershell
.\packaging\windows\build-installer.ps1
```

The script builds `ivms-web` in release mode and generates
`ivms-rs\dist\windows\ivms-web-setup-0.2.1.exe`. The wizard asks once for NVR
host/port/user/password, dashboard port, and dashboard password; it installs
under `%LOCALAPPDATA%\Programs\ivms-web`, creates shortcuts, optionally enables
autostart, and includes an uninstaller. The NVR password is kept encrypted with
DPAPI for the installing user.

Silent/unattended deployment is supported:

```powershell
.\ivms-web-setup-0.2.1.exe /VERYSILENT /NORESTART /HOST=192.168.1.64 `
  /NVRPORT=80 /USER=admin /WEBPORT=8099 `
  /PASSWORD_FILE=C:\temp\nvr.txt /PANEL_PASSWORD_FILE=C:\temp\panel.txt
```

`PASSWORD_FILE` and `PANEL_PASSWORD_FILE` let the installer read secrets from
temporary files instead of interactive prompts; it encrypts/hashes them and
deletes the temporary copies.

### Linux (systemd user service, no sudo)

**Prebuilt package:** download `ivms-web-linux-amd64.tar.gz` (and its
`.sha256` checksum) from
[GitHub Releases](https://github.com/teksuox/ivms-rs/releases), extract it, and
run `./install.sh`. The package includes `ivms-web`, the `ivms` CLI, `go2rtc`,
ONNX Runtime, the YOLOX-Nano model, their license texts, and the
install/uninstall scripts.

To build the package yourself on Linux (or WSL), with
`tools/go2rtc/go2rtc_linux_amd64`, `tools/go2rtc/LICENSE`, and the
`tools/vision/` files present:

```bash
cd ivms-rs
./packaging/linux/build-package.sh
tar xzf dist/linux/ivms-web-linux-amd64.tar.gz
cd ivms-web-linux-amd64
./install.sh
```

The installer stays in your home directory, configures
`~/.config/systemd/user/ivms-web.service`, creates a desktop entry and tray
icon, and optionally enables linger. It asks for NVR connection data and a
dashboard password. The NVR password is encrypted with user-scoped
`systemd-creds` when available; otherwise it falls back to
`~/.config/ivms-web/password` with mode `0600`.

```bash
systemctl --user status ivms-web
journalctl --user -u ivms-web -f
systemctl --user restart ivms-web
./uninstall.sh          # keep configuration and data
./uninstall.sh --purge  # also remove config, state, and stored secrets
```

Pushing a tag matching `v*` triggers `.github/workflows/release.yml`, which
runs the test suite, builds the Windows installer and the Linux package (both
`ivms` and `ivms-web`), and attaches the installer, tarball, and checksums to
the GitHub Release.

## HTTP routes

| Route | Auth | Purpose |
|---|---|---|
| `GET /login` | Public | Login page (or initial password setup) |
| `POST /api/login` | Public | Validate dashboard password and set session cookie |
| `POST /api/setup` | Public only before setup | Create the initial dashboard password |
| `POST /api/logout` | Session | Clear cookie |
| `GET /` | Session | Embedded dashboard UI |
| `GET /wall` | Session | Open the wall view directly |
| `GET /settings` | Session | Open the settings view directly |
| `GET /vision` | Session | Person detection, automatic schedule, and Telegram alerts UI |
| `GET /api/state` | Session | Device info, channels, status (3 s cache), live-video metadata |
| `GET /api/snapshot?id=<stream>` | Session | ISAPI JPEG snapshot (4 s cache) |
| `POST /api/config` | Session | Save hidden cameras, auto-hide, and order |
| `GET /api/settings` | Session | Non-secret settings and status |
| `POST /api/settings/nvr` | Session | Test and apply NVR host/port/user/password |
| `POST /api/settings/panel` | Session | Change dashboard password (requires current password) |
| `POST /api/settings/autostart` | Session | Enable/disable autostart |
| `GET /api/vision/state` | Session | Detection state, per-camera boxes/snapshots, schedule, Telegram status |
| `GET /api/vision/config` | Session | Schedule, detection threshold, and Telegram configuration (token is never returned) |
| `POST /api/vision/schedule` | Session | Save enabled flag, start/end `HH:MM`, and weekday list |
| `POST /api/vision/detection` | Session | Save `minConfidence` (0.30–0.90) used to accept person detections |
| `POST /api/vision/telegram` | Session | Save Telegram chat ID, cooldown, enabled flag, and optionally token |
| `POST /api/vision/telegram/test` | Session | Send a test photo to Telegram |
| `POST /api/vision/telegram/preview` | Session | Send the current annotated snapshots of cameras detecting people |
| `POST /api/vision/start` | Session | Start detection now (`required` distinct cameras, default 3) |
| `POST /api/vision/stop` | Session | Stop detection now |
| `GET /api/vision/image?id=<camera>` | Session | Latest analyzed JPEG snapshot for a camera |
| `GET /api/recordings?channel=&date=` | Session | Search recorded clips for a day |
| `POST /api/playback` | Session | Start a temporary playback stream (`speed` 1/2/4/8) |
| `POST /api/playback/stop` | Session | Stop and release a playback |
| `POST /api/download/prepare` | Session | Validate channel/date/range and issue a one-time MP4 download token |
| `GET /api/download?token=…` | Session | Stream the generated MP4 |

`POST` requests must include `X-Requested-With: ivms-web` and a matching
`Origin` header.

## Compatibility notes

- Developed against Hikvision-compatible DVR/NVR firmware exposing ISAPI over
  HTTP Digest and RTSP tracks; analog channels and InputProxy IP channels are
  both supported.
- The device may report `size="0"` on some XML lists and publish channels with
  different key names (`videoInputEnabled`/`resDesc`); the parser accepts these
  variants.
- InputProxy channels may not provide ISAPI snapshots (`400 Invalid XML
  Content`); the UI then relies on RTSP video directly.
- Video is H.264 (no audio). MSE playback requires stream encryption to be
  disabled on the recorder; H.265 playback in the browser is not implemented.
- Recording times use the recorder's clock (returned with a literal `Z`)
  without timezone conversion.
- Long RTSP playback sessions are closed by the recorder after roughly 200 s
  of content; MP4 export works around this with 180 s chunks and a 15 s
  no-packet watchdog, falling back to MPEG-PS download when needed.

## Credits and AI disclosure

- **Author and maintainer:** Teksuox ([@teksuox](https://github.com/teksuox)).
- **Made with AI:** code and documentation were created with AI assistance
  (OpenCode coding agent, DeepSeek V4.1 Flash model), directed and reviewed by
  the author. AI-generated output can contain errors; review it before relying
  on it.
- **go2rtc:** optional live-video sidecar by AlexxIT and contributors, licensed
  under MIT. It is not committed to this repository; release packages include
  it together with its license text (`LICENSE-go2rtc.txt`).
- **YOLOX:** person detection uses the official YOLOX-Nano ONNX model from
  [Megvii-BaseDetection/YOLOX](https://github.com/Megvii-BaseDetection/YOLOX),
  licensed under Apache-2.0. Release packages include the model with
  `LICENSE-YOLOX.txt`.
- **ONNX Runtime:** Microsoft's inference runtime, licensed under MIT, loaded
  dynamically (`onnxruntime.dll`/`libonnxruntime.so`); release packages include
  the runtime and `LICENSE-onnxruntime.txt`.
- **Telegram:** optional alerts use the Telegram Bot API; this project is
  independent and not affiliated with or endorsed by Telegram.
- **Rust dependencies:** see [`ivms-rs/Cargo.lock`](ivms-rs/Cargo.lock); each
  crate remains under its own license (including `ort`, `image`, and `chrono`
  for vision support).
- **Trademarks:** Hikvision, iVMS-4200, and other product names are trademarks
  of their respective owners. This project is independent and is not
  affiliated with, endorsed by, or sponsored by Hikvision. No Hikvision
  binaries, SDKs, or proprietary source code are distributed here; ISAPI
  endpoint names are used only for interoperability.

You are responsible for complying with applicable laws, privacy rules, and
device terms when using the software. See [CREDITS.md](CREDITS.md) for the full
notices and disclaimers. This is not legal advice.

## License

[MIT](LICENSE) — free and open source, including commercial use. You may use,
copy, modify, and distribute the software provided you keep the copyright and
permission notice in [LICENSE](LICENSE). The software is provided "as is",
without warranty or liability, as set out in the license.

go2rtc is a separate project under its own MIT license. YOLOX and its model
are licensed under Apache-2.0, and ONNX Runtime is licensed under MIT. When
distributed in a release package they are accompanied by their license texts;
other third-party components remain under their respective licenses. See
[CREDITS.md](CREDITS.md) for credits, AI disclosure, trademark and legal
notices.
