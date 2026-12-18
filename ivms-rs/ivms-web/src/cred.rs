//! Almacén local de la contraseña del NVR.
//!
//! Windows usa **DPAPI** en el ámbito del usuario actual: el fichero solo lo
//! puede descifrar la misma cuenta de Windows que instaló la aplicación.
//!
//! En Linux/macOS el instalador entrega la contraseña por
//! `IVMS_PASSWORD_FILE` (systemd-creds); este módulo cubre el respaldo manual
//! con un fichero `0600`.

use std::fs;
use std::path::{Path, PathBuf};

/// Ruta por defecto del almacén, cuando no se pasa `--credentials`.
///
/// Windows: `%LOCALAPPDATA%\ivms-web\credentials.dat` (DPAPI).
/// Linux: fichero del instalador por usuario en `~/.config/ivms-web`:
/// `ivms-web.cred` si existe (systemd-creds) o `password` (0600) si no.
pub fn default_path() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("ivms-web").join("credentials.dat")
    }
    #[cfg(not(windows))]
    {
        let dir = config_dir();
        let cred = dir.join("ivms-web.cred");
        if cred.is_file() {
            cred
        } else {
            dir.join("password")
        }
    }
}

/// Carpeta de configuración por usuario (`$XDG_CONFIG_HOME/ivms-web` o
/// `~/.config/ivms-web`), la misma que usa `install.sh`.
#[cfg(not(windows))]
pub fn config_dir() -> PathBuf {
    let non_empty = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(x) = non_empty("XDG_CONFIG_HOME") {
        return x.join("ivms-web");
    }
    if let Some(h) = non_empty("HOME") {
        return h.join(".config").join("ivms-web");
    }
    PathBuf::from("/etc/ivms-web")
}

pub fn save(path: &Path, password: &str) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }

    #[cfg(windows)]
    {
        let data = dpapi::protect(password.as_bytes())?;
        fs::write(path, data)?;
    }
    #[cfg(not(windows))]
    {
        // En Linux el instalador puede guardar la contraseña cifrada con
        // systemd-creds; el panel la actualiza sin dejar secretos en argv.
        #[cfg(target_os = "linux")]
        if is_systemd_cred(path) {
            return save_systemd_cred(path, password);
        }
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(password.as_bytes())?;
        f.write_all(b"\n")?;
    }

    Ok(())
}

pub fn load(path: &Path) -> Option<String> {
    if is_systemd_cred(path) {
        // Las credenciales systemd llegan descifradas por IVMS_PASSWORD_FILE.
        return None;
    }
    let raw = fs::read(path).ok()?;
    if raw.is_empty() {
        return None;
    }

    #[cfg(windows)]
    let text = String::from_utf8(dpapi::unprotect(&raw).ok()?).ok()?;
    #[cfg(not(windows))]
    let text = String::from_utf8(raw).ok()?;

    let text = text.trim_end_matches(['\r', '\n']).to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// El instalador de Linux usa `ivms-web.cred` para systemd-creds y
/// `password` (0600) como respaldo.
fn is_systemd_cred(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        path.extension().and_then(|e| e.to_str()) == Some("cred")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

/// Cifra con `systemd-creds encrypt --user` leyendo la contraseña por stdin
/// y sustituye el fichero solo si el comando termina bien.
#[cfg(target_os = "linux")]
fn save_systemd_cred(path: &Path, password: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let tmp = path.with_extension("cred.tmp");
    let _ = fs::remove_file(&tmp);
    let mut child = Command::new("systemd-creds")
        .args(["encrypt", "--user", "--name=ivms_password", "-"])
        .arg(&tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar systemd-creds: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(password.as_bytes());
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let _ = fs::remove_file(&tmp);
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("systemd-creds no pudo cifrar la contraseña: {err}").into());
    }
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };

    /// No mostrar ninguna ventana del sistema durante el cifrado.
    const UI_FORBIDDEN: u32 = 0x1;

    fn input(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let bytes = unsafe {
            std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec()
        };
        unsafe {
            LocalFree(out.pbData as *mut c_void);
        }
        bytes
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut inp = input(data);
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &mut inp,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(take(out))
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut inp = input(data);
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &mut inp,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(take(out))
    }
}
