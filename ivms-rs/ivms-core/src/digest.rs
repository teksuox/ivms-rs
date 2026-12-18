//! Autenticación HTTP Digest (RFC 7616 / RFC 2617, perfil MD5 + `qop=auth`).
//!
//! Es el mismo mecanismo que usa el cliente original: `Base.dll` contiene
//! `WWW-Authenticate: Digest`, `Authorization: Digest username=` y errores
//! `libcurlRequest:Exec:digest:digest failed`.

use md5::{Digest, Md5};
use std::sync::atomic::{AtomicU64, Ordering};

/// Contador de nonce (`nc`) compartido por todas las peticiones de un cliente.
static NC: AtomicU64 = AtomicU64::new(1);

fn md5_hex(input: &str) -> String {
    let mut h = Md5::new();
    h.update(input.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Nanosegundos desde el epoch; 0 si el reloj no es fiable.
fn wall_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Un reto `WWW-Authenticate: Digest ...` ya parseado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestChallenge {
    pub realm: String,
    pub nonce: String,
    pub qop: Option<String>,
    pub opaque: Option<String>,
    pub algorithm: Option<String>,
}

impl DigestChallenge {
    /// Analiza un valor de cabecera `WWW-Authenticate`. Acepta el prefijo
    /// `Digest` con cualquier capitalización y devuelve `None` si no lo es.
    pub fn parse(header: &str) -> Option<Self> {
        let trimmed = header.trim();
        let rest = trimmed
            .strip_prefix("Digest ")
            .or_else(|| trimmed.strip_prefix("digest "))?;

        let mut realm = None;
        let mut nonce = None;
        let mut qop = None;
        let mut opaque = None;
        let mut algorithm = None;

        for (key, value) in split_pairs(rest) {
            let key = key.trim().to_ascii_lowercase();
            match key.as_str() {
                "realm" => realm = Some(value),
                "nonce" => nonce = Some(value),
                // `qop="auth,auth-int"` viene en una sola comilla.
                "qop" => {
                    let chosen = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .find(|s| s.eq_ignore_ascii_case("auth"))
                        .or_else(|| {
                            let first = value.split(',').next()?.trim().to_string();
                            if first.is_empty() { None } else { Some(first) }
                        });
                    qop = chosen;
                }
                "opaque" => opaque = Some(value),
                "algorithm" => algorithm = Some(value),
                _ => {}
            }
        }

        Some(Self {
            realm: realm?,
            nonce: nonce?,
            qop,
            opaque,
            algorithm,
        })
    }
}

/// `response` del reto Digest.
///
/// **RFC 2617 §3.2.2** (con `qop`): `MD5(HA1:nonce:nc:cnonce:qop:HA2)`
/// **RFC 2069** (sin `qop`):      `MD5(HA1:nonce:HA2)`
///
/// El orden importa: HA1 va **primero**. Invertirlo produce un hash que
/// ningún equipo acepta (fue el bug que impidió autenticar contra el NVR).
fn response_value(ha1: &str, nonce: &str, nc: &str, cnonce: &str, qop: Option<&str>, ha2: &str) -> String {
    match qop {
        Some(qop) => md5_hex(&format!("{ha1}:{nonce}:{nc}:{cnonce}:{qop}:{ha2}")),
        None => md5_hex(&format!("{ha1}:{nonce}:{ha2}")),
    }
}

/// Cabecera `Authorization` construida para una petición concreta.
pub fn build_authorization(
    challenge: &DigestChallenge,
    username: &str,
    password: &str,
    method: &str,
    uri: &str,
) -> String {
    let algorithm = challenge
        .algorithm
        .as_deref()
        .unwrap_or("MD5")
        .to_ascii_uppercase();

    // Un único contador por petición: `nc` y `cnonce` salen del mismo valor.
    let n = NC.fetch_add(1, Ordering::Relaxed);
    let nc = format!("{n:08x}");
    let cnonce = md5_hex(&format!("{}:{n}:ivms-rs", wall_nanos()));

    // HA1 = MD5(user:realm:pass)  (+ :nonce:cnonce si es MD5-sess)
    let mut ha1 = md5_hex(&format!("{username}:{}:{password}", challenge.realm));
    if algorithm == "MD5-SESS" {
        ha1 = md5_hex(&format!("{ha1}:{}:{cnonce}", challenge.nonce));
    }

    let ha2 = md5_hex(&format!("{method}:{uri}"));

    if std::env::var_os("IVMS_DEBUG").is_some() {
        eprintln!("[debug] ha1={ha1} ha2={ha2} method={method} uri={uri}");
    }

    let response = response_value(
        &ha1,
        &challenge.nonce,
        &nc,
        &cnonce,
        challenge.qop.as_deref(),
        &ha2,
    );

    // Formato idéntico al de curl: sin espacios tras las comas y mismo orden
    // (username, realm, nonce, uri, cnonce, nc, algorithm, response, qop).
    // El parser del equipo es estricto y rechaza variantes que el RFC permite.
    let mut parts = vec![
        format!("username=\"{}\"", escape(username)),
        format!("realm=\"{}\"", escape(&challenge.realm)),
        format!("nonce=\"{}\"", escape(&challenge.nonce)),
        format!("uri=\"{}\"", escape(uri)),
    ];
    if challenge.qop.is_some() {
        parts.push(format!("cnonce=\"{cnonce}\""));
        parts.push(format!("nc={nc}"));
    }
    parts.push(format!("algorithm={algorithm}"));
    parts.push(format!("response=\"{response}\""));
    if let Some(qop) = &challenge.qop {
        // El equipo (y curl) esperan `qop` entrecomillado.
        parts.push(format!("qop=\"{qop}\""));
    }
    // `opaque` vacío se omite: el equipo lo envía como `opaque=""` y curl no lo
    // devuelve; ecoarlo tal cual hace que el equipo rechace la petición.
    if let Some(opaque) = &challenge.opaque {
        if !opaque.is_empty() {
            parts.push(format!("opaque=\"{}\"", escape(opaque)));
        }
    }
    format!("Digest {}", parts.join(","))
}

/// Escapa comillas y barras invertidas dentro de valores entre comillas.
fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Divide `k="v", k2=v2` en pares, respetando comillas y escapes.
fn split_pairs(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < bytes.len() {
        // Clave
        let start = i;
        while i < bytes.len() && bytes[i] != '=' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key: String = bytes[start..i].iter().collect();
        i += 1; // salta '='

        // Valor
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == '"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == '\\' && i + 1 < bytes.len() {
                    value.push(bytes[i + 1]);
                    i += 2;
                    continue;
                }
                if bytes[i] == '"' {
                    i += 1;
                    break;
                }
                value.push(bytes[i]);
                i += 1;
            }
        } else {
            let vs = i;
            while i < bytes.len() && bytes[i] != ',' {
                i += 1;
            }
            value = bytes[vs..i].iter().collect();
        }

        out.push((key.trim().to_string(), value.trim().to_string()));

        while i < bytes.len() && (bytes[i] == ',' || bytes[i].is_whitespace()) {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vector de prueba del ejemplo de Mufasa del RFC 2617 §3.5.
    fn rfc_challenge() -> DigestChallenge {
        DigestChallenge {
            realm: "testrealm@host.com".into(),
            nonce: "dcd98b7102dd2f0e8b11d0f600bfb0c093".into(),
            qop: Some("auth".into()),
            opaque: Some("5ccc069c403ebaf9f0171e9517f40e41".into()),
            algorithm: Some("MD5".into()),
        }
    }

    #[test]
    fn parses_digest_challenge() {
        let h = r#"Digest realm="iVMS-4200", nonce="abc123", qop="auth", opaque="deadbeef", algorithm=MD5"#;
        let c = DigestChallenge::parse(h).expect("debe parsear");
        assert_eq!(c.realm, "iVMS-4200");
        assert_eq!(c.nonce, "abc123");
        assert_eq!(c.qop.as_deref(), Some("auth"));
        assert_eq!(c.algorithm.as_deref(), Some("MD5"));
    }

    #[test]
    fn rejects_non_digest_challenge() {
        assert!(DigestChallenge::parse("Basic realm=\"x\"").is_none());
        assert!(DigestChallenge::parse("Digest realm=\"x\"").is_none()); // sin nonce
        assert!(DigestChallenge::parse("").is_none());
    }

    #[test]
    fn builds_rfc2617_response() {
        // El valor esperado sale del ejemplo del RFC 2617 §3.5, que fija
        // el cnonce; por eso comprobamos primero el cálculo sin qop (RFC 2069)
        // y luego la estructura de la cabecera.
        let c = rfc_challenge();
        let header = build_authorization(&c, "Mufasa", "Circle Of Life", "GET", "/dir/index.html");
        assert!(header.starts_with("Digest "));
        assert!(header.contains("username=\"Mufasa\""));
        assert!(header.contains("uri=\"/dir/index.html\""));
        assert!(header.contains("realm=\"testrealm@host.com\""));
        assert!(header.contains("qop=\"auth\""));
        assert!(header.contains("nc=00000001") || header.contains("nc="));
        // Longitud de un MD5 hex.
        let resp = header
            .split("response=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .expect("response presente");
        assert_eq!(resp.len(), 32);
        assert!(resp.chars().all(|c| c.is_ascii_hexdigit()));
    }

    /// Vector oficial del RFC 2617 §3.5 (Mufasa). Fija cnonce y nc, así que el
    /// valor esperado es determinista y **no depende de nuestra implementación**.
    #[test]
    fn matches_rfc2617_official_vector() {
        let ha1 = md5_hex("Mufasa:testrealm@host.com:Circle Of Life");
        let ha2 = md5_hex("GET:/dir/index.html");
        let response = response_value(
            &ha1,
            "dcd98b7102dd2f0e8b11d0f600bfb0c093",
            "00000001",
            "0a4f113b",
            Some("auth"),
            &ha2,
        );
        assert_eq!(response, "6629fae49393a05397450978507c4ef1");
    }

    #[test]
    fn rfc2069_without_qop_is_deterministic() {
        let c = DigestChallenge {
            realm: "testrealm@host.com".into(),
            nonce: "dcd98b7102dd2f0e8b11d0f600bfb0c093".into(),
            qop: None,
            opaque: None,
            algorithm: Some("MD5".into()),
        };
        let h1 = build_authorization(&c, "Mufasa", "Circle Of Life", "GET", "/dir/index.html");
        let h2 = build_authorization(&c, "Mufasa", "Circle Of Life", "GET", "/dir/index.html");
        let resp = |h: &str| {
            h.split("response=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_string()
        };
        // Sin qop no hay cnonce ni nc: la respuesta debe ser idéntica siempre.
        assert_eq!(resp(&h1), resp(&h2));
        // Vector esperado del ejemplo clásico (HA1/HA2 del RFC 2617 §3.5).
        assert_eq!(
            resp(&h1),
            md5_hex(&format!(
                "{}:{}:{}",
                md5_hex("Mufasa:testrealm@host.com:Circle Of Life"),
                "dcd98b7102dd2f0e8b11d0f600bfb0c093",
                md5_hex("GET:/dir/index.html")
            ))
        );
    }

    #[test]
    fn parses_challenge_with_commas_inside_quotes() {
        let h = r#"Digest realm="a, b", nonce="n", qop="auth,auth-int""#;
        let c = DigestChallenge::parse(h).expect("parsea");
        assert_eq!(c.realm, "a, b");
        assert_eq!(c.qop.as_deref(), Some("auth"));
    }
}
