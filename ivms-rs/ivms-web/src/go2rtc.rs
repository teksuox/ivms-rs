//! Sidecar go2rtc: convierte el RTSP del NVR en MSE para el navegador.
//!
//! go2rtc se arranca como proceso hijo con una configuración efímera: solo
//! puertos, una ruta base aleatoria y `origin: "*"` (el WebSocket del dashboard
//! vive en otro puerto). Las credenciales del NVR **no se escriben en disco**:
//! los streams se registran con `PATCH /api/streams` (modifica solo memoria).

use ivms_core::{live_url_with_id, RtspStyle};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Puertos candidatos para la API de go2rtc (1984 es el habitual).
const PORTS: std::ops::Range<u16> = 1984..2000;

pub struct Go2rtc {
    /// Base de la API: `http://127.0.0.1:1985/<token>`
    api: String,
    /// Puerto de la API (el navegador lo usa para el WebSocket).
    pub port: u16,
    /// Ruta base aleatoria: `/<token>`.
    pub base: String,
    /// Versión reportada por go2rtc.
    pub version: String,
    child: Option<Child>,
    /// Job Object de Windows con «matar al cerrar»: si ivms-web termina
    /// como sea (menú Salir, Administrador de tareas), go2rtc muere con
    /// él y nunca queda huérfano. En otros sistemas va a 0.
    #[cfg(windows)]
    job: usize,
    config_path: PathBuf,
    client: reqwest::blocking::Client,
    registered: HashSet<String>,
    last_sync: Instant,
}

impl Go2rtc {
    /// Arranca go2rtc si el binario está disponible.
    ///
    /// Escucha **siempre** en `127.0.0.1`: el panel lo alcanza directamente y,
    /// para el modo LAN, sus bytes pasan por el relay autenticado. Así el vídeo
    /// nunca queda accesible sin sesión.
    pub fn start() -> Option<Self> {
        let exe = find_binary()?;
        remove_stale_configs();

        let api_host = "127.0.0.1";
        let port = free_port(api_host)?;
        let base = format!("/{}", token());

        let config_path = std::env::temp_dir().join(format!(
            "ivms-web-go2rtc-{}.yaml",
            std::process::id()
        ));
        // Solo puertos, ruta y origen. Ninguna credencial.
        let yaml = format!(
            "log:\n  level: warning\n\
             api:\n  listen: \"{api_host}:{port}\"\n  origin: \"*\"\n  base_path: \"{base}\"\n\
             rtsp:\n  listen: \"\"\n\
             webrtc:\n  listen: \"\"\n"
        );
        fs::write(&config_path, yaml).ok()?;

        let mut command = Command::new(&exe);
        command
            .arg("-config")
            .arg(&config_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        // ivms-web es un proceso sin consola (vive en la bandeja): sin esta
        // bandera, go2rtc —que es de consola— abriría su propia ventana.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }

        // En Linux, si ivms-web muere (incluido Ctrl+C), el kernel manda
        // SIGTERM a go2rtc: no queda ningún hijo huérfano.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                command.pre_exec(|| {
                    let _ = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
        }

        let mut child = command.spawn().ok()?;

        #[cfg(windows)]
        let job = assign_kill_on_close_job(&child);
        install_ctrl_handler(child.id());

        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .ok()?;
        let api = format!("http://127.0.0.1:{port}{base}");

        // Espera a que la API responda (hasta ~6 s).
        let started = Instant::now();
        let mut version = String::new();
        while started.elapsed() < Duration::from_secs(6) {
            if let Ok(resp) = client.get(format!("{api}/api")).send() {
                if let Ok(v) = resp.json::<Value>() {
                    version = v
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string();
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        if version.is_empty() {
            let _ = child.kill();
            let _ = child.wait();
            #[cfg(windows)]
            close_job(job);
            let _ = fs::remove_file(&config_path);
            return None;
        }

        Some(Self {
            api,
            port,
            base,
            version,
            child: Some(child),
            #[cfg(windows)]
            job,
            config_path,
            client,
            registered: HashSet::new(),
            last_sync: Instant::now(),
        })
    }

    /// Registra (una sola vez) los streams de los canales con vídeo.
    ///
    /// `cam<id>` usa el substream (rejilla) y `cam<id>h` el principal (vista
    /// grande). Se llama tras cada refresco de estado; un canal que vuelve a
    /// tener vídeo se registra en cuanto aparece.
    pub fn ensure_streams(
        &mut self,
        channels: &[Value],
        nvr_host: &str,
        nvr_port: u16,
        user: &str,
        password: &str,
    ) {
        // Cada 10 s se contrasta con go2rtc qué streams siguen existiendo;
        // si el sidecar se reinició, se vuelven a registrar.
        if self.last_sync.elapsed() >= Duration::from_secs(10) {
            self.last_sync = Instant::now();
            if let Ok(resp) = self.client.get(format!("{}/api/streams", self.api)).send() {
                if let Ok(Value::Object(map)) = resp.json::<Value>() {
                    self.registered.retain(|name| map.contains_key(name));
                }
            }
        }

        for c in channels {
            let has_video = c.get("hasVideo").and_then(Value::as_bool).unwrap_or(false);
            if !has_video {
                continue;
            }
            let Some(id) = c.get("id").and_then(Value::as_str) else {
                continue;
            };
            let main = c.get("streamId").and_then(Value::as_u64).map(|n| n as u32);
            let sub = c.get("subStreamId").and_then(Value::as_u64).map(|n| n as u32);

            for (suffix, sid) in [("", sub.or(main)), ("h", main)] {
                let Some(sid) = sid else { continue };
                let name = format!("cam{id}{suffix}");
                if self.registered.contains(&name) {
                    continue;
                }
                let src = live_url_with_id(
                    nvr_host,
                    nvr_port,
                    sid,
                    RtspStyle::Isapi,
                    Some((user, password)),
                );
                let ok = self
                    .client
                    .patch(format!("{}/api/streams", self.api))
                    .query(&[("name", name.as_str()), ("src", src.as_str())])
                    .send()
                    .map(|r| r.status().is_success())
                    .unwrap_or(false);
                if ok {
                    self.registered.insert(name);
                }
            }
        }
    }

    /// Registra un stream temporal de reproducción (`pb_…`).
    ///
    /// El nombre y la URL los decide el servidor; el navegador solo recibe el
    /// nombre. Al desconectar el consumidor go2rtc deja de tirar del NVR.
    pub fn register_playback(&self, name: &str, src: &str) -> bool {
        self.client
            .patch(format!("{}/api/streams", self.api))
            .query(&[("name", name), ("src", src)])
            .send()
            .map(|r| r.status().is_success())
            .unwrap_or(false)
    }

    /// Olvida los streams de las cámaras registrados hasta ahora.
    ///
    /// Se usa al cambiar la conexión del NVR desde el panel: el siguiente
    /// `/api/state` los vuelve a registrar con el host y las credenciales
    /// nuevos.
    pub fn reset_streams(&mut self) {
        let names: Vec<String> = self.registered.drain().collect();
        for name in names {
            self.remove_stream(&name);
        }
        self.last_sync = Instant::now();
    }

    /// Borra un stream registrado en memoria.
    ///
    /// La API de go2rtc 1.10 recibe **el nombre en `src`** (no en `name`) y,
    /// tras borrarlo, intenta limpiar el YAML: con streams añadidos en caliente
    /// responde `400 yaml: path not exist` aunque el borrado ya se hizo. Por eso
    /// se comprueba el resultado real en la lista de streams.
    pub fn remove_stream(&self, name: &str) -> bool {
        let url = format!("{}/api/streams", self.api);
        let _ = self
            .client
            .delete(&url)
            .query(&[("src", name)])
            .send();
        self.client
            .get(&url)
            .send()
            .ok()
            .and_then(|r| r.json::<Value>().ok())
            .map(|v| v.get(name).is_none())
            .unwrap_or(false)
    }
}

impl Go2rtc {
    /// Detiene el sidecar y borra su configuración temporal. Lo llama el
    /// cierre ordenado (menú «Salir» de la bandeja) y también `Drop`.
    pub fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(windows)]
        if self.job != 0 {
            close_job(self.job);
            self.job = 0;
        }
        let _ = fs::remove_file(&self.config_path);
    }
}

impl Drop for Go2rtc {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Job Object con `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: el kernel mata a
/// go2rtc cuando se cierra el último handle del job (al salir ivms-web).
#[cfg(windows)]
fn assign_kill_on_close_job(child: &Child) -> usize {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JobObjectExtendedLimitInformation,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        let process = child.as_raw_handle() as HANDLE;
        if AssignProcessToJobObject(job, process) == 0 {
            windows_sys::Win32::Foundation::CloseHandle(job);
            return 0;
        }
        job as usize
    }
}

#[cfg(windows)]
fn close_job(job: usize) {
    if job != 0 {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(job as windows_sys::Win32::Foundation::HANDLE);
        }
    }
}

/// Borra configuraciones temporales de ejecuciones anteriores que hayan
/// quedado huérfanas (más de una hora). Las actuales solo contienen puertos,
/// ruta y origen; los streams viven en memoria.
fn remove_stale_configs() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("ivms-web-go2rtc-") || !name.ends_with(".yaml") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| {
                t.elapsed()
                    .map(|e| e > Duration::from_secs(3600))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Nombres del ejecutable de go2rtc según la plataforma.
fn binary_names() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &[
            "go2rtc.exe",
            "go2rtc_windows_amd64.exe",
            "go2rtc_windows_arm64.exe",
        ]
    }
    #[cfg(target_os = "macos")]
    {
        &["go2rtc", "go2rtc_darwin_amd64", "go2rtc_darwin_arm64"]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        &["go2rtc", "go2rtc_linux_amd64", "go2rtc_linux_arm64"]
    }
}

/// Busca el ejecutable de go2rtc: variable, junto al binario, en `tools/`
/// subiendo por los directorios padre, o en el PATH.
fn find_binary() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("IVMS_GO2RTC") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }

    let names = binary_names();
    let mut roots = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }

    for root in roots {
        let mut dir: Option<&Path> = Some(root.as_path());
        for _ in 0..7 {
            let Some(d) = dir else { break };
            for &name in names {
                for candidate in [d.join(name), d.join("tools").join("go2rtc").join(name)] {
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
            dir = d.parent();
        }
    }

    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            for &name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Primer puerto libre en el rango habitual.
fn free_port(host: &str) -> Option<u16> {
    PORTS.into_iter().find(|port| {
        TcpListener::bind((host, *port))
            .map(|l| {
                drop(l);
                true
            })
            .unwrap_or(false)
    })
}

/// Token aleatorio (suficiente para que una web ajena no adivine la ruta).
fn token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("g2r{nanos:x}{:x}", std::process::id())
}

/// Al cerrar con Ctrl+C / cerrar consola, mata al hijo antes de salir.
#[cfg(windows)]
fn install_ctrl_handler(pid: u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static CHILD: AtomicU32 = AtomicU32::new(0);

    type Bool = i32;
    extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> Bool>,
            add: Bool,
        ) -> Bool;
        fn OpenProcess(access: u32, inherit: Bool, pid: u32) -> *mut core::ffi::c_void;
        fn TerminateProcess(handle: *mut core::ffi::c_void, code: u32) -> Bool;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> Bool;
    }

    unsafe extern "system" fn handler(_ctrl: u32) -> Bool {
        let pid = CHILD.load(Ordering::SeqCst);
        if pid != 0 {
            // PROCESS_TERMINATE = 0x0001
            let handle = OpenProcess(0x0001, 0, pid);
            if !handle.is_null() {
                TerminateProcess(handle, 1);
                CloseHandle(handle);
            }
        }
        // 0 => deja actuar al manejador por defecto (termina ivms-web).
        0
    }

    CHILD.store(pid, Ordering::SeqCst);
    unsafe {
        SetConsoleCtrlHandler(Some(handler), 1);
    }
}

#[cfg(not(windows))]
fn install_ctrl_handler(_pid: u32) {}
