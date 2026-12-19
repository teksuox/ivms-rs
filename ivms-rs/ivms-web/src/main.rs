//! Dashboard web local para equipos Hikvision (ISAPI).
//!
//! Sirve una página en `http://127.0.0.1:8099` con el estado en vivo de los
//! canales, vídeo MSE a través de un sidecar go2rtc, miniaturas ISAPI de
//! respaldo y la opción de **ocultar las cámaras sin vídeo**. El HTML/CSS/JS
//! va embebido: no hay build de frontend.

// En Windows el programa no tiene ventana de consola: vive en la bandeja
// de notificaciones (ver `tray.rs`) y no estorba en la barra de tareas.
// Los modos de consola (`--save-credentials`, `--set-panel-password`,
// `--help`) se adjuntan a la consola del padre al arrancar.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod auth;
mod autostart;
mod cred;
mod export;
mod go2rtc;
mod relay;
mod speed;
mod telegram;
mod vision;
#[cfg(windows)]
mod tray;
#[cfg(target_os = "linux")]
mod tray_linux;

use clap::Parser;
use go2rtc::Go2rtc;
use ivms_core::recordings::{day_span, playback_times, valid_date, Clip};
use ivms_core::{live_url_with_id, playback_url_with_id, IsapiClient, RtspStyle};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
#[cfg(windows)]
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

/// Puerto web por defecto de la instalación real.
const DEFAULT_WEB_PORT: u16 = 8099;

/// Interfaz embebida en el binario.
const INDEX: &str = include_str!("index.html");

/// Página de acceso (también embebida).
const LOGIN: &str = include_str!("login.html");

/// Página de prueba de detección de personas (embebida, sin CDN).
const VISION_PAGE: &str = include_str!("vision.html");

/// Icono del programa: el mismo `.ico` va incrustado en el EXE de Windows
/// (ver `build.rs`) y aquí se sirve como favicon del panel.
const FAVICON_ICO: &[u8] = include_bytes!("assets/ivms-web.ico");
const FAVICON_SVG: &[u8] = include_bytes!("assets/ivms-web.svg");

/// Registro del programa. En Windows (sin consola) va al fichero
/// `ivms-web.log` de la carpeta de datos; en Linux/macOS a stderr, que es
/// el journal cuando lo ejecuta systemd. Nunca usa `println!` en modo
/// servidor: sin consola, eso podría abortar el proceso.
///
/// Cada línea lleva fecha y hora, y el puerto de la instancia si se llamó a
/// `log_set_tag`, para poder seguir dos instancias en el mismo fichero.
fn log_line(msg: &str) {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let tag = LOG_TAG.get().map(String::as_str).unwrap_or("");
    let line = if tag.is_empty() {
        format!("[{stamp}] {msg}")
    } else {
        format!("[{stamp}] {tag} {msg}")
    };
    #[cfg(windows)]
    {
        if let Some(path) = log_path() {
            if std::fs::metadata(&path)
                .map(|m| m.len() > LOG_MAX_BYTES)
                .unwrap_or(false)
            {
                let _ = std::fs::rename(&path, path.with_extension("log.1"));
            }
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(f, "{line}");
            }
        }
    }
    #[cfg(not(windows))]
    eprintln!("{line}");
}

/// Tamaño a partir del cual `ivms-web.log` se rota a `ivms-web.log.1`.
const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;

static LOG_TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Identifica esta instancia en el registro (por ejemplo `[8100]`).
fn log_set_tag(tag: String) {
    let _ = LOG_TAG.set(tag);
}

#[cfg(windows)]
fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir());
    let dir = base.join("ivms-web");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("ivms-web.log"))
}

/// Aviso de los modos de consola del instalador. En Windows solo se imprime
/// si se pudo adjuntar la consola del padre (ver `attach_parent_console`);
/// si el instalador lo lanzó sin consola, va al fichero de registro.
fn report(msg: &str) {
    #[cfg(windows)]
    {
        if CONSOLE_ATTACHED.load(Ordering::SeqCst) {
            println!("{msg}");
        } else {
            log_line(msg);
        }
    }
    #[cfg(not(windows))]
    println!("{msg}");
}

/// Momentos en los que el proceso necesita consola de verdad
/// (`--save-credentials`, `--set-panel-password`, ayuda/versión).
/// En Windows el binario es de subsistema gráfico y arranca sin consola,
/// así que se adjunta a la del proceso padre solo en esos modos.
#[cfg(windows)]
fn utility_mode() -> bool {
    std::env::args().skip(1).any(|a| {
        matches!(
            a.as_str(),
            "--save-credentials" | "--set-panel-password" | "-h" | "--help" | "-V" | "--version"
        )
    })
}

#[cfg(windows)]
static CONSOLE_ATTACHED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn attach_parent_console() {
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    // ATTACH_PARENT_PROCESS = -1 (0xFFFFFFFF)
    let ok = unsafe { AttachConsole(u32::MAX) };
    CONSOLE_ATTACHED.store(ok != 0, Ordering::SeqCst);
}

#[cfg(windows)]
fn show_error_box(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |s: &str| -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    };
    let body = wide(text);
    let caption = wide("ivms-web");
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Estado de la interfaz (qué cámaras están ocultas).
const CONFIG_FILE: &str = "ivms-web-state.json";

/// Evita martillear al equipo: cada recogida cuesta 4 peticiones ISAPI.
const CACHE_TTL: Duration = Duration::from_secs(3);

/// Las miniaturas se cachean para no pedir 10 JPEG a la vez.
const SNAP_TTL: Duration = Duration::from_secs(4);

/// Reproducciones simultáneas: cada una ocupa un consumidor RTSP del NVR.
const PLAYBACK_LIMIT: usize = 3;

/// Una reproducción olvidada (pestaña cerrada sin avisar) se libera sola.
const PLAYBACK_TTL: Duration = Duration::from_secs(6 * 3600);

/// Una descarga preparada caduca si el navegador no la pide enseguida.
const EXPORT_TTL: Duration = Duration::from_secs(120);

/// Respuesta HTTP cuyo cuerpo se genera al vuelo (descargas de vídeo).
type Resp = Response<Box<dyn Read + Send>>;

/// Reproducción temporal registrada en go2rtc.
struct PlaybackEntry {
    name: String,
    started: Instant,
    /// Proxy que inyecta `Scale` mientras go2rtc usa esta reproducción. Al
    /// soltar la entrada se cierra el listener y no queda ningún puerto abierto.
    _proxy: Option<speed::SpeedProxy>,
}

/// Conexión activa con el NVR: se sustituye entera al guardar la
/// configuración desde el panel, sin reiniciar el servidor.
#[derive(Clone)]
struct Nvr {
    host: String,
    port: u16,
    user: String,
    /// Solo en memoria y en el almacén cifrado; nunca se envía al navegador.
    password: String,
    client: Arc<IsapiClient>,
}

/// Todo lo que comparten los hilos que atienden peticiones.
struct Ctx {
    nvr: Mutex<Nvr>,
    config: Mutex<UiState>,
    cache: Mutex<Option<(Instant, Value)>>,
    snapshots: Mutex<HashMap<u32, (Instant, Vec<u8>)>>,
    /// Motor de detección de personas (YOLOX-Nano + ONNX Runtime).
    vision: Arc<vision::Vision>,
    /// Canal lógico → track de grabación (101, 901…); se refresca cada 2 min.
    tracks: Mutex<Option<(Instant, Vec<(String, u32)>)>>,
    /// Reproducciones temporales registradas en go2rtc y su antigüedad.
    playbacks: Mutex<Vec<PlaybackEntry>>,
    go2rtc: Mutex<Option<Go2rtc>>,
    auth: Arc<Mutex<auth::Auth>>,
    throttle: Mutex<auth::Throttle>,
    /// Descargas preparadas y todavía no pedidas.
    exports: Mutex<HashMap<String, export::Plan>>,
    /// Descargas en curso (el NVR reparte su ancho de banda).
    active_exports: Arc<AtomicUsize>,
    live_port: Option<u16>,
    /// Serializa los cambios de configuración (dos guardados a la vez
    /// podrían pisar la contraseña o el fichero a medias).
    settings_lock: Mutex<()>,
    config_path: PathBuf,
    credentials_path: PathBuf,
    listen: String,
    web_port: u16,
    no_browser: bool,
    insecure: bool,
    /// Comando con el que relanzar la aplicación al iniciar sesión.
    launch: autostart::LaunchSpec,
}

#[derive(Parser, Debug)]
#[command(
    name = "ivms-web",
    version,
    about = "Dashboard web local para el cliente ISAPI/RTSP en Rust"
)]
struct Cli {
    /// IP o URL del equipo (ej. 192.168.1.64)
    #[arg(long, env = "IVMS_HOST")]
    host: Option<String>,

    /// Puerto HTTP del equipo. 80 en este DVR; el 8000 es el de la SDK
    #[arg(long, env = "IVMS_PORT")]
    port: Option<u16>,

    /// Usuario
    #[arg(long, env = "IVMS_USER")]
    user: Option<String>,

    /// Contraseña (mejor por la variable IVMS_PASSWORD)
    #[arg(long, env = "IVMS_PASSWORD")]
    password: Option<String>,

    /// Fichero de configuración JSON (host, puerto, usuario, puerto web)
    #[arg(long, env = "IVMS_CONFIG")]
    config: Option<String>,

    /// Guarda la contraseña cifrada y sale (la lee de --password-from o stdin)
    #[arg(long)]
    save_credentials: bool,

    /// Fichero temporal del que leer la contraseña para --save-credentials
    #[arg(long)]
    password_from: Option<String>,

    /// Ruta del almacén de credenciales
    #[arg(long)]
    credentials: Option<String>,

    /// Fichero de autenticación del panel (hash y secreto de sesión)
    #[arg(long, env = "IVMS_AUTH")]
    auth: Option<String>,

    /// Define la contraseña del panel y sale (la lee de --password-from o stdin)
    #[arg(long)]
    set_panel_password: bool,

    /// Ignorar errores de certificado TLS
    #[arg(long)]
    insecure: bool,

    /// Dirección de escucha del dashboard
    #[arg(long, env = "IVMS_LISTEN")]
    listen: Option<String>,

    /// Puerto del dashboard
    #[arg(long, env = "IVMS_WEB_PORT")]
    web_port: Option<u16>,

    /// No abrir el navegador automáticamente
    #[arg(long, env = "IVMS_NO_BROWSER")]
    no_browser: bool,
}

/// Configuración no secreta que escribe el instalador.
#[derive(Debug, Default)]
struct FileConfig {
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    listen: Option<String>,
    web_port: Option<u16>,
    no_browser: Option<bool>,
}

impl FileConfig {
    fn load(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            log_line(&format!("aviso: {} no es JSON válido", path.display()));
            return Self::default();
        };
        Self {
            host: text_field(&v, "host"),
            port: number_field(&v, &["port"]),
            user: text_field(&v, "user"),
            listen: text_field(&v, "listen"),
            web_port: number_field(&v, &["web_port", "webPort"]),
            no_browser: bool_field(&v, &["no_browser", "noBrowser"]),
        }
    }
}

fn text_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn number_field(v: &Value, keys: &[&str]) -> Option<u16> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(Value::as_u64))
        .and_then(|n| u16::try_from(n).ok())
}

fn bool_field(v: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_bool))
}

/// Configuración por defecto (donde la deja el instalador o, si no existe,
/// donde puede crearla el panel la primera vez que se guarda).
fn default_config_path() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join("ivms-web").join("config.json"))
            .unwrap_or_else(|| PathBuf::from("config.json"))
    }
    #[cfg(not(windows))]
    {
        let etc = PathBuf::from("/etc/ivms-web/config.json");
        if etc.is_file() {
            return etc;
        }
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(x).join("ivms-web").join("config.json");
        }
        if let Some(h) = std::env::var_os("HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(h)
                .join(".config")
                .join("ivms-web")
                .join("config.json");
        }
        etc
    }
}

fn absolute_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|d| d.join(&path))
            .unwrap_or(path)
    }
}

/// Qué cámaras tiene ocultas el usuario y en qué orden las quiere ver.
#[derive(Debug, Default)]
struct UiState {
    hidden: Vec<String>,
    auto_hide: bool,
    order: Vec<String>,
}

impl UiState {
    fn load() -> Self {
        fs::read_to_string(CONFIG_FILE)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .map(|v| Self {
                hidden: string_list(&v, "hidden"),
                auto_hide: v.get("autoHide").and_then(Value::as_bool).unwrap_or(false),
                order: string_list(&v, "order"),
            })
            .unwrap_or_default()
    }

    fn save(&self) {
        let v = json!({
            "hidden": self.hidden,
            "autoHide": self.auto_hide,
            "order": self.order,
        });
        let _ = fs::write(CONFIG_FILE, v.to_string());
    }
}

fn string_list(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Lee la contraseña del instalador desde su entrada estándar.
fn read_stdin_secret() -> Result<String, Box<dyn std::error::Error>> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(clean_secret(&s))
}

/// Texto de un secreto: admite UTF-8 (con o sin BOM), UTF-16LE y ANSI.
fn decode_secret(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(s) => s.to_string(),
        // El instalador de Windows escribe ANSI si la contraseña no es Unicode.
        Err(_) => body.iter().map(|&b| b as char).collect(),
    }
}

fn clean_secret(s: &str) -> String {
    s.trim_start_matches('\u{feff}')
        .trim_end_matches(['\r', '\n'])
        .to_string()
}

/// Lee la contraseña de un temporal del instalador y lo borra sin dejar rastro.
fn read_secret_file(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let bytes = fs::read(path)?;

    let len = bytes.len();
    if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
        use std::io::Write;
        let _ = f.write_all(&vec![b'\0'; len]);
        let _ = f.flush();
    }
    let _ = fs::remove_file(path);

    Ok(clean_secret(&decode_secret(&bytes)))
}

/// Orden: `--password`/`IVMS_PASSWORD` > `IVMS_PASSWORD_FILE` > almacén cifrado.
fn resolve_password(cli: &Cli, credentials: &Path) -> Result<String, Box<dyn std::error::Error>> {
    if let Some(p) = cli.password.clone() {
        if !p.is_empty() {
            return Ok(p);
        }
    }
    if let Ok(p) = std::env::var("IVMS_PASSWORD") {
        if !p.is_empty() {
            return Ok(p);
        }
    }
    if let Ok(path) = std::env::var("IVMS_PASSWORD_FILE") {
        let bytes = fs::read(&path)
            .map_err(|e| format!("no se pudo leer IVMS_PASSWORD_FILE ({path}): {e}"))?;
        let p = clean_secret(&decode_secret(&bytes));
        if !p.is_empty() {
            return Ok(p);
        }
    }
    if let Some(p) = cred::load(credentials) {
        return Ok(p);
    }
    Err("falta la contraseña: usa IVMS_PASSWORD, IVMS_PASSWORD_FILE o instala con el asistente".into())
}

/// Identidad propia de la aplicación en Windows: la ventana se agrupa en la
/// barra de tareas bajo «ivms-web» con su icono, en lugar del icono genérico.
/// La aplicación no emite notificaciones del sistema (nada de toasts de
/// Windows ni permisos de notificación del navegador): sus avisos son solo
/// los mensajes internos del panel.
#[cfg(windows)]
fn set_app_user_model_id() {
    let id: Vec<u16> = "ivms-rs.ivms-web"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ =
            windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
    }
}

#[cfg(not(windows))]
fn set_app_user_model_id() {}

fn main() {
    set_app_user_model_id();
    #[cfg(windows)]
    if utility_mode() {
        attach_parent_console();
    }
    if let Err(e) = run() {
        let msg = e.to_string();
        #[cfg(windows)]
        {
            if utility_mode() || CONSOLE_ATTACHED.load(Ordering::SeqCst) {
                eprintln!("error: {msg}");
            } else {
                log_line(&format!("error: {msg}"));
                show_error_box(&msg);
            }
        }
        #[cfg(not(windows))]
        eprintln!("error: {msg}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    // Configuración del instalador (sin secretos).
    let config_path = absolute_path(
        cli.config
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(default_config_path),
    );
    let file = FileConfig::load(Some(&config_path));
    let credentials = absolute_path(
        cli.credentials
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(cred::default_path),
    );

    // Modo del instalador: guardar la contraseña cifrada y salir.
    if cli.save_credentials {
        let password = match cli.password_from.as_deref() {
            Some(path) => read_secret_file(Path::new(path))?,
            None => read_stdin_secret()?,
        };
        if password.is_empty() {
            return Err("la contraseña está vacía".into());
        }
        cred::save(&credentials, &password)?;
        report(&format!("credenciales guardadas en {}", credentials.display()));
        return Ok(());
    }

    let auth_path = absolute_path(
        cli.auth
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(auth::default_path),
    );

    // Modo del instalador: definir la contraseña del panel y salir.
    if cli.set_panel_password {
        let password = match cli.password_from.as_deref() {
            Some(path) => read_secret_file(Path::new(path))?,
            None => read_stdin_secret()?,
        };
        let mut store = auth::Auth::load(auth_path.clone());
        store.set_password(&password)?;
        report(&format!(
            "contraseña del panel guardada en {}",
            auth_path.display()
        ));
        return Ok(());
    }

    let host = cli
        .host
        .clone()
        .or_else(|| file.host.clone())
        .or_else(|| std::env::var("IVMS_HOST").ok())
        .ok_or("falta --host, IVMS_HOST o el fichero de configuración")?;
    let host = host.trim().to_string();
    if host.is_empty() {
        return Err("la IP o el nombre del NVR está vacío".into());
    }
    let port = cli.port.or(file.port).unwrap_or(80);
    let user = cli
        .user
        .clone()
        .or_else(|| file.user.clone())
        .unwrap_or_else(|| "admin".to_string());
    let user = user.trim().to_string();
    if user.is_empty() {
        return Err("el usuario del NVR está vacío".into());
    }
    let listen = cli
        .listen
        .clone()
        .or_else(|| file.listen.clone())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let web_port = cli
        .web_port
        .or(file.web_port)
        .unwrap_or(DEFAULT_WEB_PORT);
    // Diferencia las líneas de registro de cada instancia en el mismo fichero.
    log_set_tag(format!("[{web_port}]"));
    let no_browser = cli.no_browser || file.no_browser.unwrap_or(false);
    let password = resolve_password(&cli, &credentials)?;

    let client = Arc::new(IsapiClient::new(
        &host,
        port,
        &user,
        &password,
        cli.insecure,
    )?);

    let bind = format!("{}:{}", listen, web_port);
    let server = Server::http(&bind).map_err(|e| format!("no se pudo escuchar en {bind}: {e}"))?;
    let url = format!("http://{}:{}/", listen, web_port);

    log_line(&format!("ivms-web escuchando en {url}"));
    log_line(&format!("  equipo:  http://{}:{}", host, port));

    let auth_store = Arc::new(Mutex::new(auth::Auth::load(auth_path.clone())));
    if auth_store.lock().unwrap().enabled() {
        log_line("  acceso:  contraseña del panel activa (sesión de 30 días)");
    } else {
        log_line("  acceso:  sin contraseña; se pedirá crearla en la primera visita");
    }

    // go2rtc convierte el RTSP en MSE para el navegador. Si no está, el
    // dashboard sigue funcionando con miniaturas ISAPI. Escucha siempre en
    // 127.0.0.1: el modo LAN pasa por el relay autenticado.
    let go2rtc = match Go2rtc::start() {
        Some(g) => {
            log_line(&format!(
                "  go2rtc:  {} · API 127.0.0.1:{} (MSE)",
                g.version, g.port
            ));
            Some(g)
        }
        None => {
            log_line("  go2rtc:  no disponible (solo miniaturas)");
            None
        }
    };

    // Con el panel escuchando en la red, el WebSocket va por un relay que
    // exige la misma cookie de sesión. Sin ella no se reenvía ni un byte.
    let loopback = listen == "localhost"
        || listen
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    let mut live_port = go2rtc.as_ref().map(|g| g.port);
    if !loopback {
        if let Some(g) = go2rtc.as_ref() {
            let first = web_port.saturating_add(1);
            match relay::start(&listen, first, g.port, &g.base, Arc::clone(&auth_store)) {
                Some(p) => {
                    live_port = Some(p);
                    log_line(&format!("  vídeo:   relay autenticado en {listen}:{p}"));
                }
                None => log_line(
                    "aviso: no se pudo abrir el relay de vídeo; en LAN se verán solo miniaturas",
                ),
            }
        }
    }

    if !no_browser {
        open_browser(&url);
    }

    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("ivms-web"));
    let launch = autostart::LaunchSpec {
        exe,
        args: format!(
            "--config \"{}\" --auth \"{}\" --credentials \"{}\"",
            config_path.display(),
            auth_path.display(),
            credentials.display()
        ),
        workdir: config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir),
    };

    let vision_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let vision_engine = Arc::new(vision::Vision::new(vision_dir));
    let ctx = Arc::new(Ctx {
        nvr: Mutex::new(Nvr {
            host,
            port,
            user,
            password,
            client,
        }),
        config: Mutex::new(UiState::load()),
        cache: Mutex::new(None),
        snapshots: Mutex::new(HashMap::new()),
        vision: Arc::clone(&vision_engine),
        tracks: Mutex::new(None),
        playbacks: Mutex::new(Vec::new()),
        go2rtc: Mutex::new(go2rtc),
        auth: auth_store,
        throttle: Mutex::new(auth::Throttle::new()),
        exports: Mutex::new(HashMap::new()),
        active_exports: Arc::new(AtomicUsize::new(0)),
        live_port,
        settings_lock: Mutex::new(()),
        config_path,
        credentials_path: credentials,
        listen,
        web_port,
        no_browser,
        insecure: cli.insecure,
        launch,
    });

    // Programador horario: arranca y para la monitorización según el horario
    // guardado en vision.json, aunque nadie tenga abierta la página /vision.
    vision::spawn_scheduler(Arc::clone(&ctx.vision), Arc::downgrade(&ctx));

    // Prueba en vivo: si IVMS_VISION_AUTOSTART=1, arranca el detector con
    // todas las cámaras con vídeo en cuanto el servidor queda disponible.
    // Solo se usa en pruebas controladas; en uso normal se inicia desde /vision.
    let vision_autostart = std::env::var("IVMS_VISION_AUTOSTART")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    if vision_autostart {
        let nvr = ctx.nvr.lock().unwrap().clone();
        match ctx.vision.start(nvr, 3) {
            Ok(()) => log_line("visión: prueba iniciada automáticamente (IVMS_VISION_AUTOSTART)"),
            Err(e) => log_line(&format!("visión: no se pudo iniciar automáticamente: {e}")),
        }
    }

    // Una petición por hilo: las descargas de grabaciones duran minutos y no
    // deben congelar el resto del panel. Sin log por petición: en la bandeja
    // no hay terminal y ese ruido no aportaba nada.
    //
    // En Windows y Linux el hilo principal queda en la bandeja de
    // notificaciones (clic = abrir panel, «Salir» = cierre ordenado); el
    // servidor HTTP vive en su propio hilo.
    #[cfg(any(windows, target_os = "linux"))]
    {
        let http_ctx = Arc::clone(&ctx);
        thread::spawn(move || {
            for request in server.incoming_requests() {
                let ctx = Arc::clone(&http_ctx);
                thread::spawn(move || handle(request, &ctx));
            }
        });

        // En un puerto distinto al de la instalación real se trata de una
        // instancia de pruebas: la bandeja lo dice para no confundirlas.
        let tray_label = if web_port == DEFAULT_WEB_PORT {
            "ivms-web".to_string()
        } else {
            format!("ivms-web · PRUEBAS · puerto {web_port}")
        };

        #[cfg(windows)]
        tray::run(&url, &tray_label);
        #[cfg(target_os = "linux")]
        tray_linux::run(&url, &tray_label);

        // Salida desde la bandeja: se para la visión y go2rtc antes de terminar.
        ctx.vision.stop();
        if let Ok(mut g) = ctx.go2rtc.lock() {
            if let Some(g) = g.as_mut() {
                g.shutdown();
            }
        }
        return Ok(());
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    {
        for request in server.incoming_requests() {
            let ctx = Arc::clone(&ctx);
            thread::spawn(move || handle(request, &ctx));
        }
        Ok(())
    }
}

/// Estado del panel y opciones de configuración (sin secretos).
fn settings_json(ctx: &Ctx) -> Value {
    let nvr = ctx.nvr.lock().unwrap();
    let auto = autostart::status();
    let panel_enabled = ctx.auth.lock().map(|a| a.enabled()).unwrap_or(false);
    let loopback = listen_is_loopback(&ctx.listen);
    let platform = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "other"
    };
    #[cfg(windows)]
    let storage = "DPAPI (tu cuenta de Windows)";
    #[cfg(target_os = "linux")]
    let storage = if ctx
        .credentials_path
        .extension()
        .and_then(|e| e.to_str())
        == Some("cred")
    {
        "systemd-creds (usuario)"
    } else {
        "archivo 0600 en tu cuenta"
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let storage = "archivo local protegido";

    json!({
        "platform": platform,
        "nvr": {
            "host": nvr.host,
            "port": nvr.port,
            "user": nvr.user,
            "hasPassword": !nvr.password.is_empty(),
        },
        "storage": storage,
        "panel": { "enabled": panel_enabled, "minLength": auth::MIN_LEN },
        "network": {
            "listen": ctx.listen,
            "webPort": ctx.web_port,
            "loopback": loopback,
            "relayPort": if loopback { None } else { Some(ctx.web_port.saturating_add(1)) },
        },
        "autostart": {
            "supported": auto.supported,
            "enabled": auto.enabled,
            "detail": auto.detail,
        },
    })
}

fn listen_is_loopback(listen: &str) -> bool {
    listen == "localhost"
        || listen
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

fn tmp_sibling(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_default();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}

/// Guarda host, puerto y usuario en `config.json` conservando el resto de
/// claves (listen, webPort, noBrowser…).
fn save_config_file(
    ctx: &Ctx,
    host: &str,
    port: u16,
    user: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = &ctx.config_path;
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    let mut obj = fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    obj.insert("host".into(), json!(host));
    obj.insert("port".into(), json!(port));
    obj.insert("user".into(), json!(user));
    if !obj.contains_key("listen") {
        obj.insert("listen".into(), json!(ctx.listen));
    }
    if !obj.contains_key("web_port") && !obj.contains_key("webPort") {
        obj.insert("webPort".into(), json!(ctx.web_port));
    }
    if !obj.contains_key("no_browser") && !obj.contains_key("noBrowser") {
        obj.insert("noBrowser".into(), json!(ctx.no_browser));
    }
    let tmp = tmp_sibling(path);
    if let Err(e) = fs::write(&tmp, Value::Object(obj).to_string()) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Mantiene `setup.ini` (datos que el instalador usa para rellenar el
/// asistente en una actualización) en sintonía con el panel. Sin secretos.
fn update_setup_ini(ctx: &Ctx, host: &str, port: u16, user: &str) {
    let Some(dir) = ctx.config_path.parent() else {
        return;
    };
    let path = dir.join("setup.ini");
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let nl = if cfg!(windows) { "\r\n" } else { "\n" };
    let mut out = String::new();
    for line in text.lines() {
        let replaced = if line.starts_with("host=") {
            format!("host={host}")
        } else if line.starts_with("port=") {
            format!("port={port}")
        } else if line.starts_with("user=") {
            format!("user={user}")
        } else if line.starts_with("webport=") {
            format!("webport={}", ctx.web_port)
        } else {
            line.to_string()
        };
        out.push_str(&replaced);
        out.push_str(nl);
    }
    let tmp = tmp_sibling(&path);
    if fs::write(&tmp, out).is_ok() && fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

/// Valida, prueba contra el NVR y guarda la conexión nueva. La contraseña
/// vacía conserva la actual; la nueva se cifra en el almacén del sistema.
fn apply_nvr_settings(ctx: &Ctx, v: &Value) -> Result<(), (u16, String)> {
    let _serial = ctx.settings_lock.lock().unwrap();
    let host = v
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if host.is_empty() {
        return Err((400, "Escribe la IP o el nombre del NVR".into()));
    }
    if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err((400, "La IP o el nombre del NVR no es válido".into()));
    }
    let port_num = v
        .get("port")
        .and_then(Value::as_u64)
        .ok_or_else(|| (400, "El puerto HTTP no es válido".to_string()))?;
    if !(1..=65535).contains(&port_num) {
        return Err((400, "El puerto HTTP debe estar entre 1 y 65535".into()));
    }
    let port = port_num as u16;
    let user = v
        .get("user")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if user.is_empty() {
        return Err((400, "Escribe el usuario del NVR".into()));
    }
    if user.chars().count() > 128 || user.chars().any(|c| c.is_control()) {
        return Err((400, "El usuario del NVR no es válido".into()));
    }
    let supplied = v.get("password").and_then(Value::as_str).unwrap_or("");
    if supplied.contains('\0') {
        return Err((400, "La contraseña del NVR no es válida".into()));
    }

    let old_password = ctx.nvr.lock().unwrap().password.clone();
    let password = if supplied.is_empty() {
        old_password.clone()
    } else {
        supplied.to_string()
    };
    if password.is_empty() {
        return Err((400, "Escribe la contraseña del NVR".into()));
    }

    // Prueba real (Digest/ISAPI) antes de tocar nada guardado.
    let client = IsapiClient::new(host, port, user, &password, ctx.insecure)
        .map_err(|e| (400, format!("Los datos del NVR no son válidos: {e}")))?;
    client
        .device_info()
        .map_err(|e| (502, format!("No se pudo conectar con el NVR: {e}")))?;
    let client = Arc::new(client);

    cred::save(&ctx.credentials_path, &password)
        .map_err(|e| (500, format!("No se pudo guardar la contraseña del NVR: {e}")))?;
    if let Err(e) = save_config_file(ctx, host, port, user) {
        let _ = cred::save(&ctx.credentials_path, &old_password);
        return Err((500, format!("No se pudo guardar la configuración: {e}")));
    }
    update_setup_ini(ctx, host, port, user);

    // Aplica en caliente: invalida cachés, quita reproducciones temporales y
    // hace que go2rtc vuelva a registrar los streams con los datos nuevos.
    let mut nvr = ctx.nvr.lock().unwrap();
    ctx.cache.lock().unwrap().take();
    ctx.snapshots.lock().unwrap().clear();
    *ctx.tracks.lock().unwrap() = None;
    ctx.exports.lock().unwrap().clear();
    {
        let mut go_guard = ctx.go2rtc.lock().unwrap();
        let mut playbacks = ctx.playbacks.lock().unwrap();
        if let Some(g) = go_guard.as_mut() {
            for p in playbacks.drain(..) {
                g.remove_stream(&p.name);
            }
            g.reset_streams();
        } else {
            playbacks.clear();
        }
    }
    *nvr = Nvr {
        host: host.to_string(),
        port,
        user: user.to_string(),
        password,
        client,
    };
    log_line(&format!(
        "conexión del NVR actualizada desde el panel: http://{}:{} (usuario {})",
        nvr.host, nvr.port, nvr.user
    ));
    Ok(())
}

/// Atiende una petición completa.
fn handle(mut request: Request, ctx: &Ctx) {
    let method = request.method().clone();
    let full = request.url().to_string();
    let (path, query) = match full.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (full.clone(), String::new()),
    };

    let ip = request
        .remote_addr()
        .map(|a| a.ip())
        .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));

    // CSRF: toda petición que cambia estado exige una cabecera que un
    // formulario de otro sitio no puede poner.
    if matches!(&method, Method::Post) && !same_origin(&request) {
        let _ = request.respond(json_error(403, "origen no permitido"));
        return;
    }

    let setup_mode = !ctx.auth.lock().unwrap().enabled();
    let public = (matches!(&method, Method::Get)
        && (path == "/login" || path == "/favicon.ico" || path == "/favicon.svg"))
        || (matches!(&method, Method::Post) && path == "/api/login")
        || (matches!(&method, Method::Post) && path == "/api/setup" && setup_mode);

    if !public && !session_valid(&request, &ctx.auth) {
        let response = if path.starts_with("/api/") {
            json_error(401, "inicia sesión")
        } else {
            redirect("/login")
        };
        let _ = request.respond(response);
        return;
    }

    let response = match (&method, path.as_str()) {
        (Method::Get, "/") => html(INDEX.to_string()),

        (Method::Get, "/favicon.ico") => {
            bytes_response(200, "image/x-icon", FAVICON_ICO.to_vec())
        }
        (Method::Get, "/favicon.svg") => {
            bytes_response(200, "image/svg+xml", FAVICON_SVG.to_vec())
        }

        (Method::Get, "/login") => {
            let setup = !ctx.auth.lock().unwrap().enabled();
            html(LOGIN.replace("__SETUP__", if setup { "true" } else { "false" }))
        }

        (Method::Post, "/api/login") => {
            // El candado se libera antes de la rama: si no, el `else`
            // volvería a bloquearlo en el mismo hilo (interbloqueo).
            let waiting = ctx.throttle.lock().unwrap().blocked(ip);
            if let Some(secs) = waiting {
                json_retry(secs)
            } else {
                let body = read_body(&mut request);
                let password = json_password(&body);
                let store = ctx.auth.lock().unwrap();
                if store.verify(&password) {
                    let token = store.issue();
                    drop(store);
                    ctx.throttle.lock().unwrap().success(ip);
                    session_started(&token)
                } else {
                    drop(store);
                    ctx.throttle.lock().unwrap().fail(ip);
                    json_error(401, "contraseña incorrecta")
                }
            }
        }

        (Method::Post, "/api/setup") => {
            let mut store = ctx.auth.lock().unwrap();
            if store.enabled() {
                json_error(409, "ya hay una contraseña configurada")
            } else {
                let body = read_body(&mut request);
                let password = json_password(&body);
                match store.set_password(&password) {
                    Ok(()) => {
                        let token = store.issue();
                        log_line(&format!(
                            "contraseña del panel creada en {}",
                            store.path().display()
                        ));
                        drop(store);
                        session_started(&token)
                    }
                    Err(e) => json_error(400, &e.to_string()),
                }
            }
        }

        (Method::Post, "/api/logout") => json_response(json!({ "ok": true }))
            .with_header(cookie_header(&format!(
                "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
                auth::COOKIE
            ))),

        // Muro a pantalla completa en otra pestaña (mismo HTML, modo wall).
        (Method::Get, "/wall") => html(INDEX.to_string()),
        // Página de configuración enlazable directamente.
        (Method::Get, "/settings") => html(INDEX.to_string()),

        // Prueba de detección de personas (YOLOX-Nano + ONNX Runtime).
        (Method::Get, "/vision") => html(VISION_PAGE.to_string()),

        (Method::Get, "/api/vision/state") => json_response(ctx.vision.status()),

        (Method::Get, "/api/vision/config") => json_response(ctx.vision.config_json()),

        (Method::Post, "/api/vision/detection") => {
            let body = read_body(&mut request);
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            match v.get("minConfidence").and_then(Value::as_f64) {
                Some(min) => match ctx.vision.set_detection(min as f32) {
                    Ok(cfg) => json_response(cfg),
                    Err(e) => json_error(400, &e),
                },
                None => json_error(400, "falta minConfidence (0.30–0.90)"),
            }
        }

        (Method::Post, "/api/vision/schedule") => {
            let body = read_body(&mut request);
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            let start = v.get("start").and_then(Value::as_str).unwrap_or("");
            let end = v.get("end").and_then(Value::as_str).unwrap_or("");
            let mut days = [false; 7];
            if let Some(list) = v.get("days").and_then(Value::as_array) {
                for (i, d) in list.iter().take(7).enumerate() {
                    days[i] = d.as_bool().unwrap_or(false);
                }
            }
            match ctx.vision.set_schedule(enabled, start, end, days) {
                Ok(cfg) => json_response(cfg),
                Err(e) => json_error(400, &e),
            }
        }

        (Method::Post, "/api/vision/telegram") => {
            let body = read_body(&mut request);
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            let chat_id = v.get("chatId").and_then(Value::as_str).unwrap_or("");
            let cooldown = v
                .get("cooldownSecs")
                .and_then(Value::as_u64)
                .unwrap_or(60);
            let token = v
                .get("token")
                .and_then(Value::as_str)
                .map(String::from);
            let clear_token = v
                .get("clearToken")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match ctx
                .vision
                .set_telegram(enabled, chat_id, cooldown, token, clear_token)
            {
                Ok(cfg) => json_response(cfg),
                Err(e) => json_error(400, &e),
            }
        }

        (Method::Post, "/api/vision/telegram/test") => match ctx.vision.telegram_test() {
            Ok(v) => json_response(v),
            Err(e) => json_error(400, &e),
        },

        (Method::Post, "/api/vision/telegram/preview") => {
            match ctx.vision.telegram_preview() {
                Ok(v) => json_response(v),
                Err(e) => json_error(400, &e),
            }
        }

        (Method::Post, "/api/vision/start") => {
            let body = read_body(&mut request);
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let required = v
                .get("required")
                .and_then(Value::as_u64)
                .unwrap_or(3)
                .clamp(1, 16) as usize;
            let nvr = ctx.nvr.lock().unwrap().clone();
            match ctx.vision.start(nvr, required) {
                Ok(()) => json_response(ctx.vision.status()),
                Err(e) => json_error(500, &e),
            }
        }

        (Method::Post, "/api/vision/stop") => {
            ctx.vision.stop();
            json_response(ctx.vision.status())
        }

        (Method::Get, "/api/vision/image") => {
            match query_param(&query, "id").and_then(|id| ctx.vision.image(&id)) {
                Some(bytes) => {
                    let mut r = bytes_response(200, "image/jpeg", bytes);
                    r.add_header(no_cache());
                    r
                }
                None => text_response(404, "sin captura"),
            }
        }

        // Miniatura JPEG real del canal: respaldo del vídeo en vivo y
        // detector de los canales "NO VIDEO" (no pasa por el cifrado).
        (Method::Get, "/api/snapshot") => match parse_id(&query) {
            Some(sid) => {
                let nvr = ctx.nvr.lock().unwrap().clone();
                let mut snapshots = ctx.snapshots.lock().unwrap();
                let fresh = snapshots
                    .get(&sid)
                    .map(|(t, _)| t.elapsed() < SNAP_TTL)
                    .unwrap_or(false);
                if !fresh {
                    let bytes = nvr.client.snapshot(sid).unwrap_or_default();
                    snapshots.insert(sid, (Instant::now(), bytes));
                }
                let bytes = snapshots
                    .get(&sid)
                    .map(|(_, b)| b.clone())
                    .unwrap_or_default();
                if bytes.is_empty() {
                    text_response(404, "sin captura")
                } else {
                    Response::new(
                        StatusCode(200),
                        vec![content_type("image/jpeg"), no_cache()],
                        Box::new(Cursor::new(bytes)) as Box<dyn Read + Send>,
                        None,
                        None,
                    )
                }
            }
            None => text_response(400, "falta id"),
        },

        (Method::Get, "/api/state") => {
            let mut guard = ctx.cache.lock().unwrap();
            let fresh = guard
                .as_ref()
                .map(|(t, _)| t.elapsed() < CACHE_TTL)
                .unwrap_or(false);
            if !fresh {
                let cfg = ctx.config.lock().unwrap();
                let nvr = ctx.nvr.lock().unwrap().clone();
                let mut go = ctx.go2rtc.lock().unwrap();
                let v = build_state(&nvr.client, &cfg, &nvr.host, go.as_ref(), ctx.live_port);
                // Los streams se registran antes de responder: la UI ya
                // puede abrir su WebSocket sin esperar.
                if let Some(g) = go.as_mut() {
                    if let Some(channels) = v.get("channels").and_then(Value::as_array) {
                        g.ensure_streams(channels, &nvr.host, 554, &nvr.user, &nvr.password);
                    }
                }
                drop(go);
                *guard = Some((Instant::now(), v));
            }
            let v = guard.as_ref().expect("cache rellenado").1.clone();
            json_response(v)
        }

        (Method::Post, "/api/config") => {
            let body = read_body(&mut request);
            if let Ok(v) = serde_json::from_str::<Value>(&body) {
                let mut cfg = ctx.config.lock().unwrap();
                if let Some(arr) = v.get("hidden").and_then(Value::as_array) {
                    cfg.hidden = arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect();
                }
                if let Some(b) = v.get("autoHide").and_then(Value::as_bool) {
                    cfg.auto_hide = b;
                }
                if v.get("order").map(Value::is_array).unwrap_or(false) {
                    cfg.order = string_list(&v, "order");
                }
                cfg.save();
                // Invalida la caché: el cliente re-renderiza al instante.
                ctx.cache.lock().unwrap().take();
            }
            json_response(json!({ "ok": true }))
        }

        // ---------- Configuración (sesión + CSRF ya exigidos arriba) ----------

        (Method::Get, "/api/settings") => {
            let mut s = settings_json(ctx);
            s["ok"] = json!(true);
            json_response(s)
        }

        // IP/puerto/usuario/contraseña del NVR. La contraseña nunca se
        // devuelve: vacía conserva la actual; una nueva se cifra al guardar.
        (Method::Post, "/api/settings/nvr") => {
            let body = read_body(&mut request);
            let v = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
            match apply_nvr_settings(ctx, &v) {
                Ok(()) => {
                    let mut s = settings_json(ctx);
                    s["ok"] = json!(true);
                    json_response(s)
                }
                Err((code, msg)) => json_error(code, &msg),
            }
        }

        // Cambio de la contraseña del panel. Exige la actual y renueva la
        // sesión de este navegador (los demás quedan fuera).
        (Method::Post, "/api/settings/panel") => {
            let body = read_body(&mut request);
            let v = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
            let current = v.get("current").and_then(Value::as_str).unwrap_or("");
            let next = v.get("password").and_then(Value::as_str).unwrap_or("");
            let waiting = ctx.throttle.lock().unwrap().blocked(ip);
            if let Some(secs) = waiting {
                json_retry(secs)
            } else {
                let mut store = ctx.auth.lock().unwrap();
                if !store.enabled() {
                    json_error(409, "todavía no hay contraseña del panel")
                } else if !store.verify(current) {
                    drop(store);
                    ctx.throttle.lock().unwrap().fail(ip);
                    json_error(403, "la contraseña actual no es correcta")
                } else {
                    let result = store.set_password(next);
                    let token = result.is_ok().then(|| store.issue());
                    drop(store);
                    match (result, token) {
                        (Ok(()), Some(token)) => {
                            ctx.throttle.lock().unwrap().success(ip);
                            log_line("contraseña del panel actualizada desde el panel");
                            let mut r = json_response(json!({ "ok": true }));
                            r.add_header(cookie_header(&format!(
                                "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
                                auth::COOKIE,
                                auth::TTL
                            )));
                            r
                        }
                        (Ok(()), None) => json_error(500, "no se pudo crear la sesión"),
                        (Err(e), _) => json_error(400, &e.to_string()),
                    }
                }
            }
        }

        // Inicio automático al abrir sesión (Windows: carpeta Inicio;
        // Linux: servicio systemd de usuario).
        (Method::Post, "/api/settings/autostart") => {
            let body = read_body(&mut request);
            let v = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
            match v.get("enabled").and_then(Value::as_bool) {
                None => json_error(400, "falta la opción de inicio automático"),
                Some(enabled) => {
                    // Si aún no existe config.json, se crea con los datos
                    // actuales (sin secretos) para que el arranque funcione.
                    let prepared = if enabled {
                        let nvr = ctx.nvr.lock().unwrap().clone();
                        save_config_file(ctx, &nvr.host, nvr.port, &nvr.user)
                            .map_err(|e| e.to_string())
                    } else {
                        Ok(())
                    };
                    match prepared {
                        Err(e) => json_error(
                            500,
                            &format!("No se pudo preparar la configuración: {e}"),
                        ),
                        Ok(()) => match autostart::set_enabled(enabled, &ctx.launch) {
                            Ok(()) => {
                                let mut s = settings_json(ctx);
                                s["ok"] = json!(true);
                                json_response(s)
                            }
                            Err(e) => json_error(500, &e),
                        },
                    }
                }
            }
        }

        // Grabaciones de un día completo (hora del NVR).
        (Method::Get, "/api/recordings") => {
            let channel = query_param(&query, "channel").unwrap_or_default();
            let date = query_param(&query, "date").unwrap_or_default();
            if valid_date(&date).is_none() {
                json_error(400, "fecha no válida (YYYY-MM-DD)")
            } else if channel.is_empty() || !channel.bytes().all(|b| b.is_ascii_digit()) {
                json_error(400, "canal no válido")
            } else {
                let nvr = ctx.nvr.lock().unwrap().clone();
                match resolve_track(&nvr.client, &ctx.tracks, &channel) {
                    None => json_error(404, "ese canal no existe en el equipo"),
                    Some(track) => {
                        let (start, end) = day_span(&date).expect("fecha ya validada");
                        match nvr.client.search_recordings(track, &start, &end) {
                            Ok(clips) => {
                                let list: Vec<Value> = clips.iter().map(clip_json).collect();
                                json_response(json!({
                                    "ok": true,
                                    "channel": channel,
                                    "track": track,
                                    "date": date,
                                    "clips": list,
                                }))
                            }
                            Err(e) => json_error(
                                502,
                                &format!("no se pudo buscar grabaciones: {e}"),
                            ),
                        }
                    }
                }
            }
        }

        // Registra una reproducción temporal en go2rtc. La URL lleva las
        // credenciales del NVR y nunca sale del servidor. Con speed > 1 se
        // intercala un proxy local que añade `Scale` al RTSP: el NVR
        // entrega la grabación acelerada de verdad (2x/4x/8x).
        (Method::Post, "/api/playback") => {
            let body = read_body(&mut request);
            let v = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
            let channel = v.get("channel").and_then(Value::as_str).unwrap_or("");
            let start = v.get("start").and_then(Value::as_str).unwrap_or("");
            let end = v.get("end").and_then(Value::as_str).unwrap_or("");
            let speed = v.get("speed").and_then(Value::as_u64).unwrap_or(1);

            if !matches!(speed, 1 | 2 | 4 | 8) {
                json_error(400, "velocidad de reproducción no válida")
            } else {
                let nvr = ctx.nvr.lock().unwrap().clone();
                match playback_times(start, end) {
                    None => json_error(400, "intervalo de reproducción no válido"),
                    Some((compact_start, compact_end)) => {
                        match resolve_track(&nvr.client, &ctx.tracks, channel) {
                            None => json_error(404, "ese canal no existe en el equipo"),
                            Some(track) => {
                                let go = ctx.go2rtc.lock().unwrap();
                                match go.as_ref() {
                                    None => json_error(503, "el vídeo no está disponible"),
                                    Some(g) => {
                                        let mut active = ctx.playbacks.lock().unwrap();
                                        // Las olvidadas se borran también del sidecar,
                                        // no solo de la lista del servidor.
                                        active.retain(|p| {
                                            let fresh = p.started.elapsed() < PLAYBACK_TTL;
                                            if !fresh {
                                                g.remove_stream(&p.name);
                                            }
                                            fresh
                                        });
                                        while active.len() >= PLAYBACK_LIMIT {
                                            let old = active.remove(0);
                                            g.remove_stream(&old.name);
                                        }

                                        match speed::start(&nvr.host, 554, speed as u32) {
                                            Err(e) => json_error(
                                                502,
                                                &format!("no se pudo preparar la velocidad: {e}"),
                                            ),
                                            Ok(proxy) => {
                                                // Con proxy, go2rtc habla con 127.0.0.1
                                                // y el proxy añade Scale al PLAY.
                                                let (src_host, src_port) = match proxy.as_ref() {
                                                    Some(p) => ("127.0.0.1", p.port),
                                                    None => (nvr.host.as_str(), 554),
                                                };
                                                let name = new_playback_name();
                                                let src = playback_url_with_id(
                                                    src_host,
                                                    src_port,
                                                    track,
                                                    &compact_start,
                                                    &compact_end,
                                                    Some((&nvr.user, &nvr.password)),
                                                );
                                                if g.register_playback(&name, &src) {
                                                    active.push(PlaybackEntry {
                                                        name: name.clone(),
                                                        started: Instant::now(),
                                                        _proxy: proxy,
                                                    });
                                                    json_response(json!({
                                                        "ok": true,
                                                        "name": name,
                                                        "channel": channel,
                                                        "track": track,
                                                        "start": start,
                                                        "end": end,
                                                        "speed": speed,
                                                    }))
                                                } else {
                                                    json_error(
                                                        502,
                                                        "go2rtc no aceptó la reproducción",
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        (Method::Post, "/api/playback/stop") => {
            let body = read_body(&mut request);
            let name = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| {
                    v.get("name")
                        .and_then(Value::as_str)
                        .map(String::from)
                })
                .unwrap_or_default();
            if !valid_playback_name(&name) {
                json_error(400, "nombre de reproducción no válido")
            } else {
                if let Some(g) = ctx.go2rtc.lock().unwrap().as_ref() {
                    g.remove_stream(&name);
                }
                ctx.playbacks
                    .lock()
                    .unwrap()
                    .retain(|p| p.name != name);
                json_response(json!({ "ok": true }))
            }
        }

        // Prepara una descarga: comprueba que hay grabación y devuelve un
        // vale de un solo uso para que el navegador pida el MP4.
        (Method::Post, "/api/download/prepare") => {
            let body = read_body(&mut request);
            let v = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
            let channel = v.get("channel").and_then(Value::as_str).unwrap_or("");
            let date = v.get("date").and_then(Value::as_str).unwrap_or("");
            let start = v.get("start").and_then(Value::as_u64).unwrap_or(0);
            let end = v.get("end").and_then(Value::as_u64).unwrap_or(0);

            if valid_date(date).is_none() {
                json_error(400, "fecha no válida (YYYY-MM-DD)")
            } else if channel.is_empty() || !channel.bytes().all(|b| b.is_ascii_digit()) {
                json_error(400, "canal no válido")
            } else if end > 86_400 || start >= end {
                json_error(400, "intervalo no válido")
            } else {
                let nvr = ctx.nvr.lock().unwrap().clone();
                match resolve_track(&nvr.client, &ctx.tracks, channel) {
                    None => json_error(404, "ese canal no existe en el equipo"),
                    Some(track) => {
                        let prepared =
                            export::plan(&nvr.client, track, channel, date, start as u32, end as u32);
                        match prepared {
                            Err(e) => json_error(409, &e),
                            Ok(plan) => {
                                let token = new_token();
                                let mut exports = ctx.exports.lock().unwrap();
                                exports.retain(|_, p| p.created.elapsed() < EXPORT_TTL);
                                exports.insert(token.clone(), plan.clone());
                                json_response(json!({
                                    "ok": true,
                                    "token": token,
                                    "filename": plan.filename,
                                    "seconds": plan.end - plan.start,
                                    "clips": plan.clips.len(),
                                }))
                            }
                        }
                    }
                }
            }
        }

        // Entrega el MP4 mientras se genera (un vale, una descarga).
        (Method::Get, "/api/download") => {
            let token = query_param(&query, "token").unwrap_or_default();
            let plan = ctx.exports.lock().unwrap().remove(&token);
            match plan {
                None => json_error(410, "la descarga caducó; vuelve a pedirla"),
                Some(plan) => {
                    let nvr = ctx.nvr.lock().unwrap().clone();
                    match export::start(
                        Arc::clone(&nvr.client),
                        plan.clone(),
                        Arc::clone(&ctx.active_exports),
                    ) {
                        Err(e) => json_error(502, &e),
                        Ok(reader) => download_response(&plan.filename, Box::new(reader)),
                    }
                }
            }
        }

        (Method::Get, "/api/rawtest") => {
            let data = vec![7u8; 2_000_000];
            download_response("test.mp4", Box::new(Cursor::new(data)))
        }

        _ => text_response(404, "no encontrado"),
    };

    let _ = request.respond(response);
}

/// Estado completo que consume la interfaz.
fn build_state(
    client: &IsapiClient,
    cfg: &UiState,
    host: &str,
    live: Option<&Go2rtc>,
    live_port: Option<u16>,
) -> Value {
    let device = client.device_info().ok();
    let analog = client.channels().unwrap_or_default();
    let ip = client.ip_channels().unwrap_or_default();

    let mut channels = Vec::new();
    for (kind, list) in [("analog", &analog), ("ip", &ip)] {
        for c in list {
            let stream = c.stream_id(false);
            channels.push(json!({
                "id": c.id,
                "name": c.name,
                "kind": kind,
                "ip": c.ip,
                "enabled": c.enabled,
                "resolution": c.resolution,
                "online": c.online,
                "status": c.status,
                "hasVideo": c.has_video(),
                "streamId": stream,
                "subStreamId": c.stream_id(true),
                "rtsp": stream.map(|s| live_url_with_id(host, 554, s, RtspStyle::Isapi, None)),
            }));
        }
    }

    let live = match live {
        Some(g) => json!({
            "enabled": true,
            "port": live_port.unwrap_or(g.port),
            "base": g.base.clone(),
            "version": g.version.clone(),
        }),
        None => json!({ "enabled": false }),
    };

    json!({
        "device": device.map(|d| json!({
            "name": d.device_name,
            "model": d.model,
            "serial": d.serial_number,
            "firmware": d.firmware_version,
            "hardware": d.hardware_version,
            "mac": d.mac_address,
        })).unwrap_or(Value::Null),
        "channels": channels,
        "hidden": cfg.hidden,
        "autoHide": cfg.auto_hide,
        "order": cfg.order,
        "live": live,
    })
}

fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        // ShellExecute directo: sin pasar por `cmd`, que abriría una
        // ventana de consola fugaz junto al proceso sin consola.
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        };
        let operation = wide("open");
        let file = wide(url);
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

fn content_type(v: &str) -> Header {
    Header::from_bytes(&b"Content-Type"[..], v.as_bytes()).expect("content-type válido")
}

fn no_cache() -> Header {
    Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).expect("cabecera válida")
}

/// Respuesta con cuerpo ya conocido.
fn bytes_response(code: u16, ctype: &str, body: Vec<u8>) -> Resp {
    let len = body.len();
    Response::new(
        StatusCode(code),
        vec![content_type(ctype)],
        Box::new(Cursor::new(body)),
        Some(len),
        None,
    )
}

fn text_response(code: u16, msg: &str) -> Resp {
    bytes_response(code, "text/plain; charset=utf-8", msg.as_bytes().to_vec())
}

/// MP4 que se está generando: sin longitud conocida (chunked).
fn download_response(filename: &str, body: Box<dyn Read + Send>) -> Resp {
    Response::new(
        StatusCode(200),
        vec![
            content_type("video/mp4"),
            no_cache(),
            Header::from_bytes(
                &b"Content-Disposition"[..],
                format!("attachment; filename=\"{filename}\"").as_bytes(),
            )
            .expect("cabecera válida"),
        ],
        body,
        None,
        None,
    )
}

/// Extrae `id=<n>` de la cadena de consulta.
fn parse_id(query: &str) -> Option<u32> {
    query_param(query, "id")?.parse().ok()
}

/// Valor de un parámetro de la cadena de consulta.
fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then(|| v.to_string())
    })
}

/// Traduce un canal lógico (`1`…`10`) a su track de grabación (`101`…`1001`).
///
/// Se cachea porque resolverlo cuesta 2–3 peticiones ISAPI; así buscar
/// grabaciones de varios días seguidos no martillea al equipo.
fn resolve_track(
    client: &IsapiClient,
    cache: &Mutex<Option<(Instant, Vec<(String, u32)>)>>,
    channel: &str,
) -> Option<u32> {
    if channel.is_empty() || !channel.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    let mut guard = cache.lock().unwrap();
    let fresh = guard
        .as_ref()
        .map(|(t, _)| t.elapsed() < Duration::from_secs(120))
        .unwrap_or(false);

    if !fresh {
        let mut list = Vec::new();
        if let Ok(channels) = client.channels() {
            for c in channels {
                if let Some(stream) = c.stream_id(false) {
                    list.push((c.id, stream));
                }
            }
        }
        if let Ok(channels) = client.ip_channels() {
            for c in channels {
                if let Some(stream) = c.stream_id(false) {
                    list.push((c.id, stream));
                }
            }
        }
        if list.is_empty() {
            // No se cachea un fallo: el próximo intento vuelve a preguntar.
            return None;
        }
        *guard = Some((Instant::now(), list));
    }

    guard
        .as_ref()
        .and_then(|(_, list)| list.iter().find(|(id, _)| id == channel).map(|(_, s)| *s))
}

fn clip_json(c: &Clip) -> Value {
    json!({
        "start": c.start,
        "end": c.end,
        "startSec": c.start_sec,
        "endSec": c.end_sec,
        "duration": c.duration,
        "codec": c.codec,
    })
}

/// Nombre opaco de una reproducción. Solo el servidor lo genera.
fn new_playback_name() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("pb_{nanos:x}{seq:x}")
}

/// Vale de un solo uso para una descarga preparada.
fn new_token() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("dl_{nanos:x}{seq:x}")
}

fn valid_playback_name(name: &str) -> bool {
    name.len() > 3
        && name.len() <= 48
        && name.starts_with("pb_")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn html(body: String) -> Resp {
    bytes_response(200, "text/html; charset=utf-8", body.into_bytes())
}

fn json_response(v: Value) -> Resp {
    bytes_response(
        200,
        "application/json; charset=utf-8",
        v.to_string().into_bytes(),
    )
}

fn read_body(request: &mut tiny_http::Request) -> String {
    let mut body = String::new();
    let _ = request.as_reader().read_to_string(&mut body);
    body
}

/// Valor de una cabecera, sin distinguir mayúsculas.
fn header_value(request: &tiny_http::Request, name: &str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
}

/// Sesión válida: cookie con firma correcta y sin caducar.
fn session_valid(request: &tiny_http::Request, store: &Arc<Mutex<auth::Auth>>) -> bool {
    let Some(header) = header_value(request, "Cookie") else {
        return false;
    };
    let Some(token) = auth::cookie(&header, auth::COOKIE) else {
        return false;
    };
    store.lock().map(|a| a.check(token)).unwrap_or(false)
}

/// CSRF: cabecera propia (inalcanzable desde otro sitio) y `Origin` coherente.
fn same_origin(request: &tiny_http::Request) -> bool {
    if header_value(request, "X-Requested-With").as_deref() != Some("ivms-web") {
        return false;
    }
    let Some(origin) = header_value(request, "Origin") else {
        return true; // clientes locales (curl) no mandan Origin
    };
    let Some(host) = header_value(request, "Host") else {
        return false;
    };
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

fn json_password(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("password")
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_default()
}

fn cookie_header(value: &str) -> Header {
    Header::from_bytes(&b"Set-Cookie"[..], value.as_bytes()).expect("cabecera válida")
}

fn session_started(token: &str) -> Resp {
    let mut r = json_response(json!({ "ok": true }));
    r.add_header(cookie_header(&format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
        auth::COOKIE,
        auth::TTL
    )));
    r
}

fn redirect(to: &str) -> Resp {
    let mut r = bytes_response(302, "text/plain; charset=utf-8", Vec::new());
    r.add_header(
        Header::from_bytes(&b"Location"[..], to.as_bytes()).expect("cabecera válida"),
    );
    r
}

fn json_error(code: u16, msg: &str) -> Resp {
    let mut r = bytes_response(
        code,
        "application/json; charset=utf-8",
        json!({ "ok": false, "error": msg }).to_string().into_bytes(),
    );
    r.add_header(no_cache());
    r
}

fn json_retry(secs: u64) -> Resp {
    let mut r = json_error(429, "demasiados intentos");
    r.add_header(
        Header::from_bytes(&b"Retry-After"[..], secs.to_string().as_bytes())
            .expect("cabecera válida"),
    );
    r
}
