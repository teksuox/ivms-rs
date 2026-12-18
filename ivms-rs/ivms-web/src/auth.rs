//! Autenticación del panel: contraseña Argon2id y sesiones firmadas.
//!
//! No se guarda la contraseña, solo su hash. La cookie de sesión es un token
//! firmado con HMAC-SHA256: `v1.<caducidad>.<nonce>.<firma>`, de modo que el
//! servidor no necesita tabla de sesiones y no se puede falsificar.

use std::collections::HashMap;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use serde_json::{json, Value};
use sha2::Sha256;

/// Nombre de la cookie de sesión.
pub const COOKIE: &str = "ivms_sid";

/// Duración de la sesión: 30 días.
pub const TTL: u64 = 30 * 24 * 60 * 60;

/// Longitud mínima de la contraseña del panel.
pub const MIN_LEN: usize = 8;

/// Ruta por defecto: junto a la configuración del instalador.
pub fn default_path() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("ivms-web").join("auth.json")
    }
    #[cfg(not(windows))]
    {
        // Instalación por usuario en Linux: ~/.config/ivms-web/auth.json
        // (el instalador pasa --auth explícito, esto cubre arranques a mano).
        crate::cred::config_dir().join("auth.json")
    }
}

pub struct Auth {
    path: PathBuf,
    hash: Option<String>,
    secret: [u8; 32],
}

impl Auth {
    pub fn load(path: PathBuf) -> Self {
        let mut secret = [0u8; 32];
        OsRng.fill_bytes(&mut secret);
        let mut hash = None;

        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                hash = v
                    .get("hash")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .filter(|s| !s.is_empty());
                if let Some(s) = v.get("secret").and_then(Value::as_str) {
                    let mut buf = [0u8; 32];
                    if s.len() == 64 && from_hex(s, &mut buf) {
                        secret = buf;
                    }
                }
            }
        }

        Self { path, hash, secret }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Hay contraseña configurada (si no, se pide crearla en la primera visita).
    pub fn enabled(&self) -> bool {
        self.hash.is_some()
    }

    pub fn set_password(&mut self, password: &str) -> Result<(), Box<dyn std::error::Error>> {
        if password.chars().count() < MIN_LEN {
            return Err(format!(
                "la contraseña del panel debe tener al menos {MIN_LEN} caracteres"
            )
            .into());
        }
        let salt = SaltString::generate(&mut OsRng);
        let hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| format!("no se pudo derivar la contraseña: {e}"))?
            .to_string();
        // Al cambiar la contraseña se renueva el secreto de firma: las
        // sesiones abiertas en otros navegadores dejan de ser válidas.
        OsRng.fill_bytes(&mut self.secret);
        self.hash = Some(hash);
        self.save()
    }

    pub fn verify(&self, password: &str) -> bool {
        let Some(hash) = self.hash.as_deref() else {
            return false;
        };
        let Ok(parsed) = PasswordHash::new(hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(dir) = self.path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        let data = json!({
            "version": 1,
            "hash": self.hash,
            "secret": to_hex(&self.secret),
        })
        .to_string();
        write_private(&self.path, data.as_bytes())?;
        Ok(())
    }

    /// Crea un token de sesión nuevo para este instante.
    pub fn issue(&self) -> String {
        let exp = now() + TTL;
        let mut nonce = [0u8; 16];
        OsRng.fill_bytes(&mut nonce);
        let payload = format!("v1.{exp}.{}", to_hex(&nonce));
        let sig = self.sign(&payload);
        format!("{payload}.{sig}")
    }

    /// Comprueba firma y caducidad del token.
    pub fn check(&self, token: &str) -> bool {
        let Some((payload, sig)) = token.rsplit_once('.') else {
            return false;
        };
        if sig.len() != 64 || !ct_eq(sig.as_bytes(), self.sign(payload).as_bytes()) {
            return false;
        }
        let mut parts = payload.split('.');
        let (Some("v1"), Some(exp)) = (parts.next(), parts.next()) else {
            return false;
        };
        exp.parse::<u64>().map(|e| e > now()).unwrap_or(false)
    }

    fn sign(&self, payload: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("clave HMAC válida");
        mac.update(payload.as_bytes());
        to_hex(&mac.finalize().into_bytes())
    }
}

/// Intentos fallidos por IP, con espera creciente.
#[derive(Default)]
pub struct Throttle {
    state: HashMap<IpAddr, Attempts>,
}

struct Attempts {
    failures: u32,
    until: Option<Instant>,
}

/// Cinco intentos libres; a partir de ahí, espera que se duplica.
const FREE_ATTEMPTS: u32 = 5;
const BASE_DELAY: u64 = 30;
const MAX_DELAY: u64 = 900;

impl Throttle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Segundos que faltan para poder reintentar.
    pub fn blocked(&mut self, ip: IpAddr) -> Option<u64> {
        let now = Instant::now();
        let a = self.state.get(&ip)?;
        let until = a.until?;
        if until <= now {
            return None;
        }
        Some((until - now).as_secs().max(1))
    }

    pub fn fail(&mut self, ip: IpAddr) {
        let a = self.state.entry(ip).or_insert(Attempts {
            failures: 0,
            until: None,
        });
        a.failures += 1;
        if a.failures >= FREE_ATTEMPTS {
            let over = (a.failures - FREE_ATTEMPTS).min(6);
            let delay = BASE_DELAY
                .saturating_mul(1u64 << over)
                .min(MAX_DELAY);
            a.until = Some(Instant::now() + Duration::from_secs(delay));
        }
    }

    pub fn success(&mut self, ip: IpAddr) {
        self.state.remove(&ip);
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn from_hex(text: &str, out: &mut [u8]) -> bool {
    if text.len() != out.len() * 2 {
        return false;
    }
    let bytes = text.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_digit(bytes[i * 2]);
        let lo = hex_digit(bytes[i * 2 + 1]);
        match (hi, lo) {
            (Some(h), Some(l)) => *slot = (h << 4) | l,
            _ => return false,
        }
    }
    true
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Comparación en tiempo constante (las longitudes ya se validan antes).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Extrae una cookie del contenido de la cabecera `Cookie`.
pub fn cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k == name).then_some(v.trim())
    })
}

/// Escribe el fichero con permisos de solo el propietario al crearlo.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        fs::write(path, data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ivms-auth-{}-{name}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("auth.json");
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn password_roundtrip_and_no_plaintext() {
        let path = temp("roundtrip");
        let mut a = Auth::load(path.clone());
        assert!(!a.enabled());
        a.set_password("clave-larga-1").unwrap();
        assert!(a.enabled());
        assert!(a.verify("clave-larga-1"));
        assert!(!a.verify("otra"));

        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("clave-larga-1"));
        assert!(text.contains("argon2"));

        let b = Auth::load(path.clone());
        assert!(b.verify("clave-larga-1"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rejects_short_password() {
        let path = temp("short");
        let mut a = Auth::load(path.clone());
        assert!(a.set_password("corta").is_err());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn session_signature_is_verified() {
        let path = temp("session");
        let mut a = Auth::load(path.clone());
        a.set_password("clave-larga-2").unwrap();
        let token = a.issue();
        assert!(a.check(&token));

        let mut chars: Vec<char> = token.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'a' { 'b' } else { 'a' };
        let tampered: String = chars.into_iter().collect();
        assert!(!a.check(&tampered));
        assert!(!a.check("v1.9999999999.deadbeef"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn expired_session_is_rejected() {
        let path = temp("expired");
        let a = Auth::load(path.clone());
        let payload = format!("v1.{}.{}", now().saturating_sub(1), "00".repeat(16));
        let sig = a.sign(&payload);
        assert!(!a.check(&format!("{payload}.{sig}")));
    }

    #[test]
    fn changing_password_invalidates_old_sessions() {
        let path = temp("rotate");
        let mut a = Auth::load(path.clone());
        a.set_password("clave-larga-3").unwrap();
        let old = a.issue();
        assert!(a.check(&old));
        a.set_password("clave-larga-4").unwrap();
        assert!(!a.check(&old));
        assert!(a.verify("clave-larga-4"));
        let fresh = a.issue();
        assert!(a.check(&fresh));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn throttle_locks_after_failures() {
        let mut t = Throttle::new();
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        for _ in 0..4 {
            t.fail(ip);
        }
        assert!(t.blocked(ip).is_none());
        t.fail(ip);
        assert!(t.blocked(ip).is_some());
        t.success(ip);
        assert!(t.blocked(ip).is_none());
    }
}
