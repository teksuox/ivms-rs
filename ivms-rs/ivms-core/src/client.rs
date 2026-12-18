//! Cliente ISAPI: HTTP + Digest contra el equipo.

use crate::digest::{build_authorization, DigestChallenge};
use crate::error::{IvmsError, Result};
use crate::models::{channels_from_body, merge_ip_status, Channel, DeviceInfo};
use crate::recordings::{download_xml, parse_search_result, search_xml, Clip, MAX_CLIPS};
use crate::xmlflat;
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use reqwest::{Method, StatusCode};
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Puerto HTTP/ISAPI por defecto de los equipos Hikvision.
pub const DEFAULT_ISAPI_PORT: u16 = 8000;
/// Puerto RTSP por defecto.
pub const DEFAULT_RTSP_PORT: u16 = 554;

const XML: &str = "application/xml; charset=utf-8";

/// Cliente para un único equipo.
pub struct IsapiClient {
    http: Client,
    /// Para descargas: una grabación de 1 GB no cabe en el plazo normal.
    stream: Client,
    base: String,
    /// Nombre o IP del equipo sin esquema ni puerto (para RTSP).
    host: String,
    username: String,
    password: String,
}

impl IsapiClient {
    /// `host` puede ser `192.168.1.64` o `https://192.168.1.64` (con esquema).
    pub fn new(
        host: &str,
        port: u16,
        username: &str,
        password: &str,
        insecure: bool,
    ) -> Result<Self> {
        let base = if host.starts_with("http://") || host.starts_with("https://") {
            host.trim_end_matches('/').to_string()
        } else {
            format!("http://{host}:{port}")
        };
        let host_only = host_without_port(host);

        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .danger_accept_invalid_certs(insecure)
            .user_agent("ivms-rs/0.1")
            .build()?;

        let stream = Client::builder()
            .timeout(Duration::from_secs(6 * 3600))
            .connect_timeout(Duration::from_secs(10))
            .danger_accept_invalid_certs(insecure)
            .user_agent("ivms-rs/0.1")
            .build()?;

        Ok(Self {
            http,
            stream,
            base,
            host: host_only,
            username: username.to_string(),
            password: password.to_string(),
        })
    }

    /// Dirección base del equipo (`http://ip:8000`).
    pub fn base_url(&self) -> &str {
        &self.base
    }

    /// Host, usuario y contraseña del equipo para RTSP (puerto 554).
    ///
    /// La contraseña solo sale de aquí hacia el cliente RTSP: no se registra
    /// ni se expone a la interfaz.
    pub fn rtsp_credentials(&self) -> (String, String, String) {
        (
            self.host.clone(),
            self.username.clone(),
            self.password.clone(),
        )
    }

    /// Petición con autenticación Digest (reintenta ante 401).
    pub fn request(&self, method: Method, path: &str, body: Option<&str>) -> Result<String> {
        Ok(self.send(&method, path, body)?.text().unwrap_or_default())
    }

    /// Igual que [`request`], pero devuelve el cuerpo **binario** (JPEG, etc.).
    pub fn request_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let resp = self.send(&Method::GET, path, None)?;
        Ok(resp.bytes()?.to_vec())
    }

    /// Envía la petición, resuelve el reto Digest y valida el código de estado.
    fn send(
        &self,
        method: &Method,
        path: &str,
        body: Option<&str>,
    ) -> Result<reqwest::blocking::Response> {
        self.send_with(&self.http, method, path, body)
    }

    fn send_with(
        &self,
        http: &Client,
        method: &Method,
        path: &str,
        body: Option<&str>,
    ) -> Result<reqwest::blocking::Response> {
        let url = format!("{}{}", self.base, path);

        let build = |extra: Option<String>| -> Result<reqwest::blocking::Response> {
            let mut rb: RequestBuilder = http.request(method.clone(), &url);
            if let Some(auth) = &extra {
                rb = rb.header(AUTHORIZATION, auth.clone());
            }
            if let Some(b) = body {
                rb = rb.header(CONTENT_TYPE, XML).body(b.to_string());
            }
            Ok(rb.send()?)
        };

        let mut resp = build(None)?;

        if resp.status() == StatusCode::UNAUTHORIZED {
            let challenge = find_digest_challenge(&resp);
            if std::env::var_os("IVMS_DEBUG").is_some() {
                eprintln!("[debug] 401 en {path}");
                for (k, v) in resp.headers().iter() {
                    if k.as_str().eq_ignore_ascii_case("www-authenticate") {
                        eprintln!("[debug] reto: {v:?}");
                    }
                }
            }
            let challenge = challenge.ok_or(IvmsError::UnsupportedAuth)?;
            let auth = build_authorization(
                &challenge,
                &self.username,
                &self.password,
                method.as_str(),
                path,
            );
            if std::env::var_os("IVMS_DEBUG").is_some() {
                eprintln!("[debug] enviamos: {auth}");
            }
            resp = build(Some(auth))?;

            if resp.status() == StatusCode::UNAUTHORIZED {
                if std::env::var_os("IVMS_DEBUG").is_some() {
                    eprintln!("[debug] segundo 401: {:?}", resp.headers().get_all(WWW_AUTHENTICATE));
                }
                let body = resp.text().unwrap_or_default();
                return Err(classify_unauthorized(&body));
            }
        }

        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().unwrap_or_default();
            return Err(IvmsError::Status {
                status: status.as_u16(),
                path: path.to_string(),
                body: truncate(&text, 400),
            });
        }

        Ok(resp)
    }

    /// Captura JPEG de un stream (`GET /ISAPI/Streaming/channels/<id>/picture`).
    ///
    /// Es la vía para mostrar miniaturas en un navegador: a diferencia del
    /// RTSP, **no pasa por el cifrado de transmisión** del equipo.
    pub fn snapshot(&self, stream_id: u32) -> Result<Vec<u8>> {
        self.request_bytes(&format!("/ISAPI/Streaming/channels/{stream_id}/picture"))
    }

    pub fn get(&self, path: &str) -> Result<String> {
        self.request(Method::GET, path, None)
    }

    pub fn put_xml(&self, path: &str, xml: &str) -> Result<String> {
        self.request(Method::PUT, path, Some(xml))
    }

    pub fn post_xml(&self, path: &str, xml: &str) -> Result<String> {
        self.request(Method::POST, path, Some(xml))
    }

    /// Busca grabaciones de un track (`101`, `201`… `901`, `1001`).
    ///
    /// `start` y `end` son instantes ISAPI (`2026-12-14T00:00:00Z`). Pagina
    /// con `searchResultPostion` manteniendo el mismo `searchID` y se detiene
    /// cuando el equipo deja de responder `MORE` o se alcanza [`MAX_CLIPS`].
    pub fn search_recordings(&self, track: u32, start: &str, end: &str) -> Result<Vec<Clip>> {
        let path = "/ISAPI/ContentMgmt/search";
        let search_id = new_search_id();
        let mut position = 0u32;
        let mut clips: Vec<Clip> = Vec::new();

        loop {
            let xml = search_xml(&search_id, track, start, end, position);
            let body = self.post_xml(path, &xml)?;
            let page = parse_search_result(&body)?;
            let got = page.clips.len();
            let more = page.has_more();
            clips.extend(page.clips);

            if !more || got == 0 || clips.len() >= MAX_CLIPS {
                break;
            }
            position = position.saturating_add(got as u32);
        }

        clips.truncate(MAX_CLIPS);
        Ok(clips)
    }

    /// Descarga el MPEG-PS de un `playbackURI` que publicó la búsqueda.
    ///
    /// El equipo ignora el intervalo del URI y entrega el archivo completo del
    /// clip a toda velocidad (medido ~60 Mbps en un DVR Hikvision); el recorte
    /// por tiempo se hace al empaquetar. `on_chunk` recibe el flujo y devuelve
    /// `false` para cortar la descarga en cuanto no hace falta más.
    pub fn download<F>(&self, playback_uri: &str, mut on_chunk: F) -> Result<u64>
    where
        F: FnMut(&[u8]) -> Result<bool>,
    {
        let xml = download_xml(playback_uri);
        let path = "/ISAPI/ContentMgmt/download";
        let mut resp = self.send_with(&self.stream, &Method::POST, path, Some(&xml))?;

        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = resp.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if !on_chunk(&buf[..n])? {
                break;
            }
        }
        Ok(total)
    }

    /// `GET /ISAPI/System/deviceInfo`
    pub fn device_info(&self) -> Result<DeviceInfo> {
        let path = "/ISAPI/System/deviceInfo";
        let body = self.get(path)?;
        DeviceInfo::from_body(&body, path)
    }

    /// `GET /ISAPI/System/Video/inputs/channels` con reserva a
    /// `/ISAPI/ContentMgmt/channels/` (NVR) si el primero no aplica.
    pub fn channels(&self) -> Result<Vec<Channel>> {
        for path in [
            "/ISAPI/System/Video/inputs/channels",
            "/ISAPI/ContentMgmt/channels/",
            "/ISAPI/Streaming/channels/",
        ] {
            match self.get(path) {
                Ok(body) => match channels_from_body(&body, path) {
                    Ok(list) if !list.is_empty() => return Ok(list),
                    Ok(_) => continue,
                    Err(_) => continue,
                },
                Err(IvmsError::Status { status: 404, .. }) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(IvmsError::Parse {
            path: "/ISAPI/System/Video/inputs/channels".into(),
            detail: "ningún endpoint de canales respondió con una lista válida".into(),
        })
    }

    /// Cámaras IP que gestiona el equipo (`InputProxy`).
    ///
    /// En un DVR/NVR con cámaras IP conectadas aparecen en canales aparte
    /// (9, 10…) y **no** en `/ISAPI/System/Video/inputs/channels`, que solo
    /// lista los canales analógicos.
    pub fn ip_channels(&self) -> Result<Vec<Channel>> {
        let path = "/ISAPI/ContentMgmt/InputProxy/channels/";
        let mut channels = channels_from_body(&self.get(path)?, path)?;

        // Estado (best effort): `online`, `chanDetectResult` y los stream IDs
        // reales. Si el equipo lo deniega seguimos con lo que tengamos.
        let status_path = "/ISAPI/ContentMgmt/InputProxy/channels/status";
        if let Ok(body) = self.get(status_path) {
            merge_ip_status(&mut channels, &body);
        }
        Ok(channels)
    }

    /// Movimiento PTZ continuo. `channel` es el identificador lógico (1, 2…).
    pub fn ptz_move(&self, channel: u32, pan: i32, tilt: i32, zoom: i32) -> Result<()> {
        let path = format!("/ISAPI/PTZCtrl/channels/{channel}/continuousmove");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<PTZData><pan>{pan}</pan><tilt>{tilt}</tilt><zoom>{zoom}</zoom></PTZData>"#
        );
        self.put_xml(&path, &xml)?;
        Ok(())
    }

    /// Detiene cualquier movimiento PTZ en curso del canal.
    pub fn ptz_stop(&self, channel: u32) -> Result<()> {
        let path = format!("/ISAPI/PTZCtrl/channels/{channel}/stop");
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<PTZData><pan>0</pan><tilt>0</tilt><zoom>0</zoom></PTZData>"#;
        self.put_xml(&path, xml)?;
        Ok(())
    }
}

/// Busca el reto `WWW-Authenticate: Digest ...` entre las cabeceras.
fn find_digest_challenge(resp: &reqwest::blocking::Response) -> Option<DigestChallenge> {
    resp.headers()
        .get_all(WWW_AUTHENTICATE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(DigestChallenge::parse)
}

/// Distingue "credenciales incorrectas" de "cuenta bloqueada" leyendo el cuerpo
/// del 401. El DVR de prueba devuelve
/// `<lockStatus>lock</lockStatus><unlockTime>1800</unlockTime>` cuando bloquea;
/// sin esos campos es un fallo de autenticación normal.
fn classify_unauthorized(body: &str) -> IvmsError {
    let map = xmlflat::flat(body);
    let locked = xmlflat::pick(&map, &["lockStatus"])
        .map(|s| s.eq_ignore_ascii_case("lock"))
        .unwrap_or(false);
    if locked {
        return IvmsError::AccountLocked {
            seconds: xmlflat::pick(&map, &["unlockTime"]).filter(|s| !s.is_empty()),
        };
    }
    IvmsError::AuthRejected
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Host sin esquema, ruta ni puerto: `http://192.168.1.64:80` → `192.168.1.64`.
fn host_without_port(host: &str) -> String {
    let raw = host
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let raw = raw.split('/').next().unwrap_or(raw);
    if let Some(rest) = raw.strip_prefix('[') {
        // IPv6 entre corchetes: `[::1]:80`.
        return rest.split(']').next().unwrap_or(rest).to_string();
    }
    match raw.rsplit_once(':') {
        Some((name, port)) if !name.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            name.to_string()
        }
        _ => raw.to_string(),
    }
}

/// Identificador único por búsqueda.
///
/// Este firmware mezcla resultados si se reutiliza el `searchID` entre
/// tracks, así que cada búsqueda lleva el suyo (con forma de UUID).
fn new_search_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);

    let a = (nanos >> 32) as u32;
    let b = ((nanos >> 16) & 0xffff) as u16;
    let c = (seq as u16 & 0x0fff) | 0x4000;
    let d = ((nanos as u16) & 0x3fff) | 0x8000;
    let e = (nanos as u64 ^ (seq << 48)) & 0xffff_ffff_ffff;
    format!("{a:08x}-{b:04x}-{c:04x}-{d:04x}-{e:012x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_base_url_with_and_without_scheme() {
        let a = IsapiClient::new("192.168.1.64", 8000, "admin", "pw", false).unwrap();
        assert_eq!(a.base_url(), "http://192.168.1.64:8000");

        let b = IsapiClient::new("https://cam.local", 443, "admin", "pw", false).unwrap();
        assert_eq!(b.base_url(), "https://cam.local");

        let c = IsapiClient::new("https://cam.local/", 443, "admin", "pw", true).unwrap();
        assert_eq!(c.base_url(), "https://cam.local");
    }

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate("abc", 10), "abc");
        assert!(truncate("áéí", 2).ends_with('…'));
    }

    #[test]
    fn extracts_rtsp_host_without_port() {
        assert_eq!(host_without_port("192.168.1.64"), "192.168.1.64");
        assert_eq!(host_without_port("http://192.168.1.64:80"), "192.168.1.64");
        assert_eq!(host_without_port("https://cam.local/"), "cam.local");
        assert_eq!(host_without_port("[::1]:8000"), "::1");
        assert_eq!(host_without_port("nvr.local:8000"), "nvr.local");
    }

    #[test]
    fn search_ids_are_unique() {
        let a = new_search_id();
        let b = new_search_id();
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[8], b'-');
    }

    /// Cuerpo real devuelto por el DVR cuando la cuenta está bloqueada.
    #[test]
    fn detects_locked_account() {
        let body = r#"<?xml version="1.0" encoding="UTF-8" ?>
<userCheck>
<statusValue>401</statusValue>
<statusString>Unauthorized</statusString>
<lockStatus>lock</lockStatus>
<unlockTime>1800</unlockTime>
<retryLoginTime>0</retryLoginTime>
</userCheck>"#;
        match classify_unauthorized(body) {
            IvmsError::AccountLocked { seconds } => {
                assert_eq!(seconds.as_deref(), Some("1800"))
            }
            other => panic!("esperaba AccountLocked, llegó {other:?}"),
        }
    }

    /// 401 sin campos de bloqueo = credenciales incorrectas.
    #[test]
    fn detects_plain_auth_failure() {
        let body = r#"<?xml version="1.0" encoding="UTF-8" ?>
<userCheck>
<statusValue>401</statusValue>
<statusString>Unauthorized</statusString>
</userCheck>"#;
        assert!(matches!(
            classify_unauthorized(body),
            IvmsError::AuthRejected
        ));
        // Respuesta vacía o inesperada también cuenta como fallo normal.
        assert!(matches!(
            classify_unauthorized(""),
            IvmsError::AuthRejected
        ));
    }
}
