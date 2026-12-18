//! Inicio automático al abrir sesión en Windows o Linux.
//!
//! En Windows se gestiona el mismo acceso directo que crea el instalador en
//! la carpeta «Inicio» del usuario (`ivms-web.lnk`), con su directorio de
//! trabajo y las rutas de configuración. En Linux se activa o desactiva el
//! servicio de usuario systemd `ivms-web.service` que instala `install.sh`.

use std::path::PathBuf;

/// Datos para lanzar de nuevo la aplicación al iniciar sesión.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct LaunchSpec {
    pub exe: PathBuf,
    pub args: String,
    pub workdir: PathBuf,
}

pub struct AutostartStatus {
    pub supported: bool,
    pub enabled: bool,
    pub detail: String,
}

pub fn status() -> AutostartStatus {
    #[cfg(windows)]
    {
        windows_status()
    }
    #[cfg(target_os = "linux")]
    {
        linux_status()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        AutostartStatus {
            supported: false,
            enabled: false,
            detail: "El inicio automático solo está disponible en Windows y Linux.".into(),
        }
    }
}

pub fn set_enabled(enabled: bool, launch: &LaunchSpec) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows_set_enabled(enabled, launch)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = launch;
        linux_set_enabled(enabled)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (enabled, launch);
        Err("El inicio automático solo está disponible en Windows y Linux.".into())
    }
}

/* ---------- Windows: acceso directo en la carpeta Inicio ---------- */

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn startup_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|p| {
                PathBuf::from(p)
                    .join("AppData")
                    .join("Roaming")
            })
        })?;
    Some(
        appdata
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup")
            .join("ivms-web.lnk"),
    )
}

#[cfg(windows)]
fn windows_status() -> AutostartStatus {
    match startup_shortcut_path() {
        Some(path) => AutostartStatus {
            supported: true,
            enabled: path.is_file(),
            detail: "Crea o quita el acceso directo de ivms-web en la carpeta Inicio de Windows."
                .into(),
        },
        None => AutostartStatus {
            supported: false,
            enabled: false,
            detail: "No se encontró la carpeta Inicio del usuario (APPDATA).".into(),
        },
    }
}

#[cfg(windows)]
fn windows_set_enabled(enabled: bool, launch: &LaunchSpec) -> Result<(), String> {
    let path = startup_shortcut_path()
        .ok_or_else(|| "No se encontró la carpeta Inicio del usuario (APPDATA).".to_string())?;
    if enabled {
        apply_shortcut(&path, launch)
    } else {
        remove_shortcut(&path)
    }
}

#[cfg(windows)]
fn remove_shortcut(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("no se pudo quitar el acceso directo de inicio: {e}")),
    }
}

/// Crea el `.lnk` con PowerShell oculto (WScript.Shell). El script va en
/// UTF-16LE/base64 (`-EncodedCommand`) para que las rutas con espacios o
/// comillas no sufran problemas de escapado.
#[cfg(windows)]
fn apply_shortcut(
    shortcut: &std::path::Path,
    launch: &LaunchSpec,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    if let Some(dir) = shortcut.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("no se pudo crear la carpeta de inicio: {e}"))?;
    }
    let target = launch.exe.display().to_string();
    let icon = format!("{target},0");
    let script = format!(
        "$ErrorActionPreference='Stop'; \
         $w=New-Object -ComObject WScript.Shell; \
         $s=$w.CreateShortcut('{}'); \
         $s.TargetPath='{}'; \
         $s.Arguments='{}'; \
         $s.WorkingDirectory='{}'; \
         $s.IconLocation='{}'; \
         $s.Description='ivms-web'; \
         $s.Save()",
        ps_quote(&shortcut.display().to_string()),
        ps_quote(&target),
        ps_quote(&launch.args),
        ps_quote(&launch.workdir.display().to_string()),
        ps_quote(&icon),
    );
    let encoded = utf16le_base64(&script);
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-EncodedCommand",
            &encoded,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("no se pudo ejecutar PowerShell para crear el acceso directo: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!(
            "PowerShell no pudo crear el acceso directo de inicio: {msg}"
        ));
    }
    if !shortcut.is_file() {
        return Err("no se creó el acceso directo de inicio".into());
    }
    Ok(())
}

#[cfg(windows)]
fn ps_quote(s: &str) -> String {
    s.replace('\'', "''")
}

/// Codifica en UTF-16LE y base64 para `powershell -EncodedCommand`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn utf16le_base64(s: &str) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/* ---------- Linux: servicio de usuario systemd ---------- */

#[cfg(target_os = "linux")]
fn linux_status() -> AutostartStatus {
    use std::process::Command;
    let out = match Command::new("systemctl")
        .args(["--user", "is-enabled", "ivms-web.service"])
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            return AutostartStatus {
                supported: false,
                enabled: false,
                detail: format!("systemd no está disponible ({e})."),
            }
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() && stdout.starts_with("enabled") {
        AutostartStatus {
            supported: true,
            enabled: true,
            detail: "Servicio de usuario systemd (ivms-web.service) activado al iniciar sesión.".into(),
        }
    } else if matches!(
        stdout.as_str(),
        "disabled" | "masked" | "indirect" | "linked" | "linked-runtime"
    ) {
        AutostartStatus {
            supported: true,
            enabled: false,
            detail: "Servicio de usuario systemd (ivms-web.service): actívalo para arrancar al iniciar sesión.".into(),
        }
    } else if stdout == "static" {
        AutostartStatus {
            supported: false,
            enabled: false,
            detail: "El servicio systemd no permite activar/desactivar el inicio automático.".into(),
        }
    } else {
        let hint = if stderr.contains("No such file") || stderr.contains("not found") {
            "No hay un servicio systemd instalado; ejecuta install.sh para activar el inicio automático.".to_string()
        } else if stderr.contains("not been booted with systemd")
            || stderr.contains("Failed to connect to bus")
        {
            "systemd de usuario no está disponible en esta sesión.".to_string()
        } else if !stderr.is_empty() {
            format!("No se pudo consultar el servicio systemd: {stderr}")
        } else {
            format!("No se pudo consultar el servicio systemd ({stdout}).")
        };
        AutostartStatus {
            supported: false,
            enabled: false,
            detail: hint,
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_set_enabled(enabled: bool) -> Result<(), String> {
    use std::process::Command;
    let action = if enabled { "enable" } else { "disable" };
    let out = Command::new("systemctl")
        .args(["--user", action, "ivms-web.service"])
        .output()
        .map_err(|e| format!("no se pudo ejecutar systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        Err(format!("systemctl --user {action} falló: {msg}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_powershell_script_in_utf16le_base64() {
        assert_eq!(utf16le_base64("A"), "QQA=");
        assert_eq!(utf16le_base64("AB"), "QQBCAA==");
        assert_eq!(utf16le_base64(""), "");
    }

    #[cfg(windows)]
    #[test]
    fn windows_shortcut_roundtrip() {
        let dir = std::env::temp_dir().join(format!("ivms-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shortcut = dir.join("ivms-web.lnk");
        let launch = LaunchSpec {
            exe: PathBuf::from(r"C:\Program Files\ivms-web\ivms-web.exe"),
            args: "--config \"C:\\Users\\A B\\AppData\\Local\\ivms-web\\config.json\"".into(),
            workdir: dir.clone(),
        };
        apply_shortcut(&shortcut, &launch).unwrap();
        assert!(shortcut.is_file());
        remove_shortcut(&shortcut).unwrap();
        assert!(!shortcut.exists());
        // Quitar dos veces no es un error.
        remove_shortcut(&shortcut).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
