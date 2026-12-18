# ivms-rs

[English](README.md) | [Español](README.es.md)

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

`ivms-web` embeds `index.html` and `login.html` with `include_str!`; there is
no npm, bundler, or separate static server.

## Requirements

- **Rust** stable toolchain and Cargo.
- **Windows builds:** target `x86_64-pc-windows-gnu` and MinGW-w64 (`gcc` and
  `windres` available in `PATH`, or MinGW installed under
  `%LOCALAPPDATA%\Programs\mingw64\bin`). The workspace `.cargo/config.toml`
  selects `gcc` as the linker.
- **Linux builds:** `build-essential`, `pkg-config`, and `libssl-dev` (for
  `reqwest`/`native-tls`).
- **go2rtc:** not committed to this repository. Download a release for your
  platform and place it at:
  - Windows: `tools/go2rtc/go2rtc_windows_amd64.exe`
  - Linux: `tools/go2rtc/go2rtc_linux_amd64`

  The `tools/` directory is ignored by Git. `ivms-web` also accepts an explicit
  path through `IVMS_GO2RTC`, looks next to the executable and in parent
  directories, and finally checks `PATH`. Without go2rtc, the dashboard still
  works with ISAPI JPEG snapshots only.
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

### File locations

| Platform | Data |
|---|---|
| Windows | `%LOCALAPPDATA%\Programs\ivms-web\` — installed binaries |
| Windows | `%LOCALAPPDATA%\ivms-web\` — `config.json`, `credentials.dat`, `auth.json`, `setup.ini`, `ivms-web-state.json`, `ivms-web.log` |
| Windows | `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\ivms-web.lnk` — optional autostart |
| Linux | `~/.local/share/ivms-web/` — binaries; `~/.local/share/applications/ivms-web.desktop` — menu entry |
| Linux | `~/.config/ivms-web/` — `config.json`, `auth.json`, `setup.ini`, `ivms-web.cred` or `password` (0600) |
| Linux | `~/.config/systemd/user/ivms-web.service`, `~/.local/state/ivms-web/` — user service and UI state |

## Per-user installers

### Windows (no administrator required)

**Prebuilt installer:** download `ivms-web-setup-0.1.0.exe` (and its `.sha256`
checksum) from [GitHub Releases](https://github.com/teksuox/ivms-rs/releases),
run it, and follow the wizard. It does not require administrator privileges.

To build the installer yourself, you need
`tools/go2rtc/go2rtc_windows_amd64.exe` and Inno Setup 6. From `ivms-rs/`

```powershell
.\packaging\windows\build-installer.ps1
```

The script builds `ivms-web` in release mode and generates
`ivms-rs\dist\windows\ivms-web-setup-0.1.0.exe`. The wizard asks once for NVR
host/port/user/password, dashboard port, and dashboard password; it installs
under `%LOCALAPPDATA%\Programs\ivms-web`, creates shortcuts, optionally enables
autostart, and includes an uninstaller. The NVR password is kept encrypted with
DPAPI for the installing user.

Silent/unattended deployment is supported:

```powershell
.\ivms-web-setup-0.1.0.exe /VERYSILENT /NORESTART /HOST=192.168.1.64 `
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
run `./install.sh`. The package includes `ivms-web`, the `ivms` CLI, `go2rtc`
(with its own license text), and the install/uninstall scripts.

To build the package yourself on Linux (or WSL), with
`tools/go2rtc/go2rtc_linux_amd64` present:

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
| `GET /api/state` | Session | Device info, channels, status (3 s cache), live-video metadata |
| `GET /api/snapshot?id=<stream>` | Session | ISAPI JPEG snapshot (4 s cache) |
| `POST /api/config` | Session | Save hidden cameras, auto-hide, and order |
| `GET /api/settings` | Session | Non-secret settings and status |
| `POST /api/settings/nvr` | Session | Test and apply NVR host/port/user/password |
| `POST /api/settings/panel` | Session | Change dashboard password (requires current password) |
| `POST /api/settings/autostart` | Session | Enable/disable autostart |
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
  under MIT. It is not committed to this repository; Linux release packages
  include it together with its license text (`LICENSE-go2rtc.txt`).
- **Rust dependencies:** see [`ivms-rs/Cargo.lock`](ivms-rs/Cargo.lock); each
  crate remains under its own license.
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

go2rtc is a separate project under its own MIT license. When distributed in a
release package it is accompanied by its license text; other third-party
components remain under their respective licenses. See [CREDITS.md](CREDITS.md)
for credits, AI disclosure, trademark and legal notices.
