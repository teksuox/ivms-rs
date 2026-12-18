//! Cliente RTSP de reproducción de grabaciones del NVR.
//!
//! El equipo entrega las grabaciones por RTSP con **búsqueda real**: la hora
//! `starttime` de la URL no es un simple adorno, sino que el flujo empieza en
//! ese instante (o en el IDR inmediatamente anterior). Además admite `Scale`,
//! así que se puede leer a 8× y tardar ~1/8 de la duración en guardar.
//!
//! El `ContentMgmt/download` de HTTP, en cambio, **ignora** `starttime` y
//! empieza siempre por el principio del clip: guardar 20 s en mitad de un clip
//! de 90 min obligaba a leer ~900 MB antes del primer fotograma.
//!
//! Este módulo implementa solo lo necesario: OPTIONS/DESCRIBE/SETUP/PLAY con
//! Digest, RTP intercalado por TCP (`$`) y despaquetizado H.264 (NAL simple,
//! STAP-A y FU-A). El audio no se negocia.

use crate::digest::{build_authorization, DigestChallenge};
use crate::error::{IvmsError, Result};
use crate::ps::Frame;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Datos de conexión y petición de reproducción.
#[derive(Debug, Clone)]
pub struct Options {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    /// Ruta con consulta, tal cual se envía al equipo:
    /// `/Streaming/tracks/101/?starttime=…&endtime=…`.
    pub path: String,
    /// Velocidad de reproducción (`Scale`).
    pub speed: u32,
    /// Tiempo máximo sin paquetes de vídeo antes de dar el segmento por
    /// terminado (el equipo no siempre cierra la conexión al llegar a
    /// `endtime`).
    pub idle: Duration,
}

impl Options {
    pub fn new(host: &str, port: u16, username: &str, password: &str, path: &str) -> Self {
        Self {
            host: host.to_string(),
            port,
            username: username.to_string(),
            password: password.to_string(),
            path: path.to_string(),
            speed: 8,
            idle: Duration::from_secs(15),
        }
    }
}

/// Resumen de una reproducción.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    /// Bytes RTP recibidos (sin contar cabeceras intercaladas).
    pub bytes: u64,
    /// Fotogramas H.264 entregados.
    pub frames: u64,
}

/// Extrae la ruta de un `playbackURI` del equipo, conservando la barra final:
/// `rtsp://ip/Streaming/tracks/101/?starttime=…` → `/Streaming/tracks/101/`.
pub fn stream_path(playback_uri: &str) -> Option<String> {
    let rest = playback_uri
        .strip_prefix("rtsp://")
        .or_else(|| playback_uri.strip_prefix("rtsps://"))?;
    let slash = rest.find('/')?;
    let path = rest[slash..].split('?').next()?;
    if path.is_empty() || path == "/" {
        return None;
    }
    Some(if path.ends_with('/') {
        path.to_string()
    } else {
        format!("{path}/")
    })
}

/// Ejecuta una reproducción y entrega los fotogramas en orden.
///
/// `on_frame` devuelve `false` para cortar (por ejemplo, al llegar al final del
/// intervalo pedido). La marca de tiempo del primer fotograma es 0 y el resto
/// son ticks de 90 kHz desde ese instante.
pub fn play<F>(opts: &Options, mut on_frame: F) -> Result<Stats>
where
    F: FnMut(&Frame) -> bool,
{
    let mut conn = Conn::connect(opts)?;

    conn.request("OPTIONS", &opts.path, &[])?;
    let (sdp, _) = conn.request("DESCRIBE", &opts.path, &[("Accept", "application/sdp")])?;
    let control = parse_video_control(&sdp).ok_or_else(|| proto("el equipo no anunció pista de vídeo"))?;

    // Directorio de la URL de sesión + control de la pista.
    let dir = opts.path.split('?').next().unwrap_or("/");
    let setup_path = if control.starts_with("rtsp://") {
        let rest = control.strip_prefix("rtsp://").unwrap_or(&control);
        match rest.find('/') {
            Some(i) => rest[i..].to_string(),
            None => control.clone(),
        }
    } else if control == "*" {
        dir.to_string()
    } else if control.starts_with('/') {
        control.clone()
    } else {
        format!("{dir}{control}")
    };

    let (_, headers) = conn.request(
        "SETUP",
        &setup_path,
        &[("Transport", "RTP/AVP/TCP;unicast;interleaved=0-1")],
    )?;
    let session = header(&headers, "session")
        .map(|s| s.split(';').next().unwrap_or(s).to_string())
        .ok_or_else(|| proto("el equipo no devolvió sesión RTSP"))?;
    // El equipo puede elegir otros canales intercalados.
    let channel = header(&headers, "transport")
        .and_then(|t| parse_interleaved(t))
        .unwrap_or(0);

    let scale = format!("{}.0", opts.speed.max(1));
    conn.request(
        "PLAY",
        &opts.path,
        &[
            ("Session", &session),
            ("Range", "npt=0.000-"),
            ("Scale", &scale),
        ],
    )?;

    // Durante la reproducción consultamos el socket con una pausa corta: el
    // equipo puede no cerrar al llegar a `endtime`, pero las respuestas al
    // keepalive seguirían reiniciando un timeout largo. El corte real es el
    // tiempo sin paquetes del canal de vídeo (`opts.idle`).
    let poll = opts.idle.min(Duration::from_millis(250));
    conn.set_read_timeout(if poll.is_zero() {
        Duration::from_millis(10)
    } else {
        poll
    })?;

    let stop = Arc::new(AtomicBool::new(false));
    let keepalive = spawn_keepalive(&conn, &opts.path, &session, stop.clone());

    let mut depack = Depacketizer::new();
    let mut stats = Stats::default();
    let mut cut = false;
    let mut failure: Option<IvmsError> = None;
    let mut last_video = Instant::now();

    while !cut {
        let (ch, payload) = match conn.next_packet() {
            Ok(packet) => packet,
            // El equipo cierra al terminar el intervalo: es el final normal.
            Err(IvmsError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) if is_idle_timeout(&e) => {
                if last_video.elapsed() >= opts.idle {
                    if stats.frames == 0 {
                        failure = Some(proto("el equipo dejó de enviar vídeo"));
                    }
                    break;
                }
                continue;
            }
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        if ch != channel {
            continue;
        }
        last_video = Instant::now();
        stats.bytes += payload.len() as u64;
        if let Some(frame) = depack.push(&payload) {
            stats.frames += 1;
            if !on_frame(&frame) {
                cut = true;
            }
        }
    }

    if failure.is_none() && !cut {
        if let Some(frame) = depack.finish() {
            stats.frames += 1;
            let _ = on_frame(&frame);
        }
    }

    stop.store(true, Ordering::Relaxed);
    let _ = keepalive.join();
    let _ = conn.set_read_timeout(Duration::from_secs(1));
    let _ = conn.request("TEARDOWN", &opts.path, &[("Session", &session)]);
    if let Some(e) = failure {
        return Err(e);
    }
    Ok(stats)
}

fn proto(detail: impl Into<String>) -> IvmsError {
    IvmsError::Parse {
        path: "rtsp".into(),
        detail: detail.into(),
    }
}

fn parse_interleaved(transport: &str) -> Option<u8> {
    let lower = transport.to_ascii_lowercase();
    let i = lower.find("interleaved=")?;
    lower[i + 12..]
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// `a=control:` de la primera pista `m=video` del SDP.
fn parse_video_control(sdp: &str) -> Option<String> {
    let mut in_video = false;
    for line in sdp.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with("m=") {
            in_video = line.starts_with("m=video");
            continue;
        }
        if in_video {
            if let Some(control) = line.strip_prefix("a=control:") {
                return Some(control.trim().to_string());
            }
        }
    }
    None
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Conexión RTSP con búfer propio.
struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
    pending: VecDeque<(u8, Vec<u8>)>,
    cseq: u32,
    challenge: Option<DigestChallenge>,
    username: String,
    password: String,
    host: String,
    port: u16,
}

impl Conn {
    fn connect(opts: &Options) -> Result<Self> {
        let addr = (opts.host.as_str(), opts.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| proto("dirección RTSP inválida"))?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
        stream.set_read_timeout(Some(opts.idle))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let _ = stream.set_nodelay(true);
        Ok(Self {
            stream,
            buf: Vec::with_capacity(64 * 1024),
            pending: VecDeque::new(),
            cseq: 0,
            challenge: None,
            username: opts.username.clone(),
            password: opts.password.clone(),
            host: opts.host.clone(),
            port: opts.port,
        })
    }

    fn set_read_timeout(&self, d: Duration) -> Result<()> {
        self.stream.set_read_timeout(Some(d))?;
        Ok(())
    }

    fn fill(&mut self, want: usize) -> Result<()> {
        let mut tmp = [0u8; 64 * 1024];
        while self.buf.len() < want {
            let n = self.stream.read(&mut tmp).map_err(read_error)?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
        Ok(())
    }

    /// Envía una petición y devuelve cuerpo y cabeceras de la respuesta 200.
    fn request(
        &mut self,
        method: &str,
        path: &str,
        extra: &[(&str, &str)],
    ) -> Result<(String, Vec<(String, String)>)> {
        let (absolute, uri) = if path.starts_with("rtsp://") || path.starts_with("rtsps://") {
            // Ya es una URI absoluta: la parte de Digest es solo la ruta.
            let rest = path.split_once("://").map(|x| x.1).unwrap_or(path);
            let p = rest.find('/').map(|i| &rest[i..]).unwrap_or("/");
            (path.to_string(), p.to_string())
        } else {
            // La línea de petición RTSP exige la URI absoluta; Digest, la ruta.
            (
                format!("rtsp://{}:{}{}", self.host, self.port, path),
                path.to_string(),
            )
        };
        for attempt in 0..2 {
            self.cseq += 1;
            let mut msg = format!("{method} {absolute} RTSP/1.0\r\nCSeq: {}\r\n", self.cseq);
            msg.push_str("User-Agent: ivms-rs/0.1\r\n");
            if let Some(challenge) = &self.challenge {
                msg.push_str(&format!(
                    "Authorization: {}\r\n",
                    build_authorization(
                        challenge,
                        &self.username,
                        &self.password,
                        method,
                        &uri
                    )
                ));
            }
            for (k, v) in extra {
                msg.push_str(&format!("{k}: {v}\r\n"));
            }
            msg.push_str("\r\n");
            self.stream.write_all(msg.as_bytes())?;
            self.stream.flush()?;

            let (status, headers, body) = self.take_response().map_err(|e| match e {
                IvmsError::Io(ref io) if io.kind() == io::ErrorKind::UnexpectedEof => {
                    proto("el equipo cerró la conexión RTSP")
                }
                other => other,
            })?;
            if status == 401 && attempt == 0 {
                if let Some(www) = header(&headers, "www-authenticate") {
                    self.challenge = DigestChallenge::parse(www);
                }
                continue;
            }
            if status != 200 {
                return Err(proto(format!(
                    "{method} devolvió {status}{}",
                    if body.is_empty() {
                        String::new()
                    } else {
                        format!(": {body}")
                    }
                )));
            }
            return Ok((body, headers));
        }
        Err(proto("no se pudo autenticar por RTSP"))
    }

    /// Lee una respuesta RTSP, guardando aparte las tramas intercaladas que ya
    /// hayan llegado por delante.
    fn take_response(&mut self) -> Result<(u16, Vec<(String, String)>, String)> {
        loop {
            if self.buf.first() == Some(&b'$') {
                if self.buf.len() < 4 {
                    self.fill(4)?;
                    continue;
                }
                let len = u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize;
                if self.buf.len() < 4 + len {
                    self.fill(4 + len)?;
                }
                let channel = self.buf[1];
                let payload = self.buf[4..4 + len].to_vec();
                self.pending.push_back((channel, payload));
                self.buf.drain(..4 + len);
                continue;
            }

            let Some(end) = find(&self.buf, b"\r\n\r\n") else {
                self.fill(self.buf.len() + 1)?;
                continue;
            };
            let head = String::from_utf8_lossy(&self.buf[..end]).to_string();
            let mut lines = head.split("\r\n");
            let status = lines
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse::<u16>().ok())
                .ok_or_else(|| proto("respuesta RTSP sin estado"))?;
            let mut headers = Vec::new();
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                }
            }
            let length = header(&headers, "content-length")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            if self.buf.len() < end + 4 + length {
                self.fill(end + 4 + length)?;
            }
            let body = String::from_utf8_lossy(&self.buf[end + 4..end + 4 + length]).to_string();
            self.buf.drain(..end + 4 + length);
            return Ok((status, headers, body));
        }
    }

    /// Siguiente trama intercalada; descarta las respuestas a los `keepalive`.
    fn next_packet(&mut self) -> Result<(u8, Vec<u8>)> {
        if let Some(packet) = self.pending.pop_front() {
            return Ok(packet);
        }
        loop {
            if self.buf.len() < 4 {
                self.fill(4)?;
            }
            if self.buf[0] != b'$' {
                self.take_response()?;
                if let Some(packet) = self.pending.pop_front() {
                    return Ok(packet);
                }
                continue;
            }
            let len = u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize;
            if self.buf.len() < 4 + len {
                self.fill(4 + len)?;
            }
            let channel = self.buf[1];
            let payload = self.buf[4..4 + len].to_vec();
            self.buf.drain(..4 + len);
            return Ok((channel, payload));
        }
    }
}

fn read_error(e: io::Error) -> IvmsError {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
            proto("el equipo dejó de enviar vídeo")
        }
        _ => e.into(),
    }
}

fn is_idle_timeout(e: &IvmsError) -> bool {
    matches!(
        e,
        IvmsError::Parse { path, detail }
            if path == "rtsp" && detail == "el equipo dejó de enviar vídeo"
    )
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Mantiene viva la sesión RTSP (el equipo la caduca a los 60 s sin peticiones).
fn spawn_keepalive(
    conn: &Conn,
    path: &str,
    session: &str,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    let stream = conn.stream.try_clone();
    let path = path.to_string();
    let session = session.to_string();
    thread::spawn(move || {
        let Ok(mut stream) = stream else { return };
        let mut cseq = 100_000u32;
        loop {
            // 25 s en tramos de 500 ms para poder parar enseguida.
            for _ in 0..50 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
            cseq += 1;
            let msg = format!(
                "OPTIONS {path} RTSP/1.0\r\nCSeq: {cseq}\r\nSession: {session}\r\nUser-Agent: ivms-rs/0.1\r\n\r\n"
            );
            if stream.write_all(msg.as_bytes()).is_err() {
                return;
            }
        }
    })
}

/// Despaquetizado H.264 desde RTP: agrupa NAL por marca de tiempo.
struct Depacketizer {
    ts: Option<u32>,
    prev_ts: Option<u32>,
    ticks: u64,
    nals: Vec<Vec<u8>>,
    idr: bool,
    fu: Option<Vec<u8>>,
}

impl Depacketizer {
    fn new() -> Self {
        Self {
            ts: None,
            prev_ts: None,
            ticks: 0,
            nals: Vec::new(),
            idr: false,
            fu: None,
        }
    }

    /// Procesa un paquete RTP. Devuelve el fotograma que se cierra, si lo hay.
    fn push(&mut self, rtp: &[u8]) -> Option<Frame> {
        if rtp.len() < 12 {
            return None;
        }
        let cc = (rtp[0] & 0x0f) as usize;
        let mut head = 12 + 4 * cc;
        if rtp[0] & 0x10 != 0 {
            if rtp.len() < head + 4 {
                return None;
            }
            let ext = u16::from_be_bytes([rtp[head + 2], rtp[head + 3]]) as usize;
            head += 4 + 4 * ext;
        }
        if rtp.len() <= head {
            return None;
        }
        let ts = u32::from_be_bytes([rtp[4], rtp[5], rtp[6], rtp[7]]);
        let mut done = None;
        if let Some(prev) = self.ts {
            if prev != ts {
                done = self.flush();
            }
        }
        self.ts = Some(ts);
        let payload = &rtp[head..];
        match payload[0] & 0x1f {
            // STAP-A
            24 => {
                let mut i = 1;
                while i + 2 <= payload.len() {
                    let len = u16::from_be_bytes([payload[i], payload[i + 1]]) as usize;
                    i += 2;
                    if i + len > payload.len() {
                        break;
                    }
                    self.add(payload[i..i + len].to_vec());
                    i += len;
                }
            }
            // FU-A
            28 => {
                if payload.len() < 3 {
                    return done;
                }
                let start = payload[1] & 0x80 != 0;
                let end = payload[1] & 0x40 != 0;
                let kind = payload[1] & 0x1f;
                if start {
                    self.fu = Some(vec![(payload[0] & 0xe0) | kind]);
                }
                if let Some(fu) = self.fu.as_mut() {
                    fu.extend_from_slice(&payload[2..]);
                }
                if end {
                    if let Some(fu) = self.fu.take() {
                        self.add(fu);
                    }
                }
            }
            0 | 12 => {}
            _ => self.add(payload.to_vec()),
        }
        done
    }

    fn add(&mut self, nal: Vec<u8>) {
        if nal.first().map(|b| b & 0x1f) == Some(5) {
            self.idr = true;
        }
        self.nals.push(nal);
    }

    fn flush(&mut self) -> Option<Frame> {
        let ts = self.ts?;
        if let Some(fu) = self.fu.take() {
            self.add(fu);
        }
        let nals = std::mem::take(&mut self.nals);
        let keyframe = std::mem::replace(&mut self.idr, false);
        if nals.is_empty() {
            return None;
        }
        let pts = match self.prev_ts {
            Some(prev) => {
                let delta = ts.wrapping_sub(prev) as u64;
                // Un salto atrás (o de más de 60 s) se ignora.
                if delta <= 90_000 * 60 {
                    self.ticks = self.ticks.wrapping_add(delta);
                }
                self.ticks
            }
            None => 0,
        };
        self.prev_ts = Some(ts);
        Some(Frame {
            pts,
            keyframe,
            nals,
        })
    }

    /// Cierra el último fotograma acumulado (fin del flujo).
    fn finish(&mut self) -> Option<Frame> {
        self.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rtp(ts: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x80, if marker { 0x80 } else { 0 }, 0, 0];
        p.extend_from_slice(&ts.to_be_bytes());
        p.extend_from_slice(&[0, 0, 0, 0]);
        p.extend_from_slice(payload);
        p
    }

    #[test]
    fn extracts_the_stream_path() {
        assert_eq!(
            stream_path(
                "rtsp://192.168.1.64/Streaming/tracks/101/?starttime=20261214T030000Z&endtime=20261214T032818Z&name=1&size=2"
            )
            .as_deref(),
            Some("/Streaming/tracks/101/")
        );
        assert_eq!(
            stream_path("rtsp://cam/Streaming/tracks/1001?starttime=x").as_deref(),
            Some("/Streaming/tracks/1001/")
        );
        assert_eq!(stream_path("http://cam/x"), None);
        assert_eq!(stream_path("rtsp://cam"), None);
    }

    #[test]
    fn parses_video_control_from_sdp() {
        let sdp = "v=0\r\na=control:*\r\nm=video 0 RTP/AVP 96\r\na=control:trackID=video\r\nm=audio 0 RTP/AVP 0\r\na=control:trackID=audio\r\n";
        assert_eq!(parse_video_control(sdp).as_deref(), Some("trackID=video"));
        assert_eq!(parse_video_control("m=audio 0 RTP/AVP 0\r\na=control:x"), None);
    }

    #[test]
    fn parses_interleaved_channels() {
        assert_eq!(
            parse_interleaved("RTP/AVP/TCP;unicast;interleaved=2-3;ssrc=1"),
            Some(2)
        );
        assert_eq!(parse_interleaved("RTP/AVP;unicast"), None);
    }

    #[test]
    fn assembles_fragmented_idr() {
        let mut d = Depacketizer::new();
        assert!(d.push(&rtp(1000, false, &[0x7c, 0x85, 0x88, 0x84])).is_none());
        assert!(d.push(&rtp(1000, false, &[0x7c, 0x05, 0x11, 0x22])).is_none());
        // Cambia la marca de tiempo: se cierra el IDR.
        let f = d.push(&rtp(5000, false, &[0x41, 0x9a])).expect("fotograma");
        assert!(f.keyframe);
        assert_eq!(f.pts, 0);
        assert_eq!(f.nals.len(), 1);
        assert_eq!(f.nals[0], vec![0x65, 0x88, 0x84, 0x11, 0x22]);
        let g = d.finish().expect("último");
        assert!(!g.keyframe);
        assert_eq!(g.pts, 4000);
    }

    #[test]
    fn decodes_single_nals_and_stap_a() {
        let mut d = Depacketizer::new();
        // STAP-A con SPS (7) y PPS (8).
        let mut stap = vec![0x78];
        for nal in [&[0x67u8, 0x64, 0x00][..], &[0x68u8, 0xee, 0x3c][..]] {
            stap.extend_from_slice(&(nal.len() as u16).to_be_bytes());
            stap.extend_from_slice(nal);
        }
        assert!(d.push(&rtp(10, false, &stap)).is_none());
        assert!(d.push(&rtp(10, false, &[0x65, 0x01])).is_none());
        let f = d.push(&rtp(20, false, &[0x41, 0x02])).expect("fotograma");
        assert!(f.keyframe);
        assert_eq!(f.nals.len(), 3);
        assert_eq!(f.pts, 0);
    }

    #[test]
    fn handles_timestamp_wrap() {
        let mut d = Depacketizer::new();
        let mut frames = Vec::new();
        for ts in [0xffff_ff00u32, 0x10, 0x20] {
            if let Some(f) = d.push(&rtp(ts, false, &[0x41, 0x01])) {
                frames.push(f.pts);
            }
        }
        if let Some(f) = d.finish() {
            frames.push(f.pts);
        }
        // 0xffffff00 → 0x10 son 0x110 ticks cruzando el límite de 32 bits.
        assert_eq!(frames, vec![0, 0x110, 0x120]);
    }

    #[test]
    fn ignores_backwards_jumps() {
        let mut d = Depacketizer::new();
        d.push(&rtp(90_000, false, &[0x41, 0x01]));
        let f = d.push(&rtp(1_000, false, &[0x41, 0x02])).expect("cierra");
        assert_eq!(f.pts, 0);
        let g = d.finish().expect("último");
        assert_eq!(g.pts, 0);
    }
}
