//! Proxy RTSP local para velocidades de reproducción.
//!
//! El NVR acepta la cabecera estándar `Scale` (2x, 4x y 8x), pero go2rtc no la
//! envía. Este módulo escucha solo en `127.0.0.1`, reenvía el RTSP tal cual y
//! añade `Scale: N` al `PLAY`. La URL y la autenticación Digest que calcula
//! go2rtc se conservan, así que el NVR valida la sesión sin que las
//! credenciales salgan del proceso.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Proxy vivo mientras dure una reproducción acelerada.
pub struct SpeedProxy {
    /// Puerto efímero en `127.0.0.1` que debe usar go2rtc.
    pub port: u16,
    stop: Arc<AtomicBool>,
    /// Conexiones aceptadas: al soltar el proxy se cierran también las que
    /// siguieran abiertas, para no dejar sesiones RTSP colgadas en el NVR.
    clients: Arc<Mutex<Vec<TcpStream>>>,
}

impl Drop for SpeedProxy {
    fn drop(&mut self) {
        // El hilo del listener comprueba la bandera cada 50 ms.
        self.stop.store(true, Ordering::Relaxed);
        for client in self.clients.lock().unwrap().iter() {
            let _ = client.shutdown(Shutdown::Both);
        }
    }
}

/// Arranca un proxy hacia `host:port` que fuerza `Scale: speed`.
///
/// Con velocidad 1 no hace falta proxy y devuelve `None`.
pub fn start(host: &str, port: u16, speed: u32) -> std::io::Result<Option<SpeedProxy>> {
    if speed <= 1 {
        return Ok(None);
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let local = listener.local_addr()?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let clients: Arc<Mutex<Vec<TcpStream>>> = Arc::new(Mutex::new(Vec::new()));
    let accepted = clients.clone();
    let host = host.to_string();

    thread::spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((client, _)) => {
                    if let Ok(tracked) = client.try_clone() {
                        accepted.lock().unwrap().push(tracked);
                    }
                    let host = host.clone();
                    thread::spawn(move || {
                        if let Err(e) = relay(client, &host, port, speed) {
                            crate::log_line(&format!("proxy de velocidad: {e}"));
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
    });

    Ok(Some(SpeedProxy { port: local, stop, clients }))
}

/// Conecta con el NVR y reenvía bytes en ambos sentidos.
fn relay(client: TcpStream, host: &str, port: u16, speed: u32) -> std::io::Result<()> {
    // En Windows el socket aceptado hereda el modo no bloqueante del listener.
    // El reenvío usa lectura bloqueante, así que hay que devolverlo a bloqueante.
    client.set_nonblocking(false)?;
    let upstream = TcpStream::connect((host, port))?;
    let _ = client.set_nodelay(true);
    let _ = upstream.set_nodelay(true);

    let mut client_read = client.try_clone()?;
    let mut upstream_write = upstream.try_clone()?;
    thread::spawn(move || {
        let _ = forward_requests(&mut client_read, &mut upstream_write, speed);
        let _ = upstream_write.shutdown(Shutdown::Both);
    });

    let mut upstream_read = upstream;
    let mut client_write = client;
    let _ = std::io::copy(&mut upstream_read, &mut client_write);
    let _ = client_write.shutdown(Shutdown::Both);
    Ok(())
}

/// Reenvía peticiones RTSP y tramas intercaladas del cliente al NVR.
///
/// El flujo del cliente mezcla texto (`PLAY`, `OPTIONS`…) con tramas RTP/RTCP
/// precedidas por `$`. Se separan para poder tocar solo las peticiones.
fn forward_requests<R: Read, W: Write>(
    client: &mut R,
    upstream: &mut W,
    speed: u32,
) -> std::io::Result<()> {
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 16 * 1024];

    loop {
        let n = client.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);

        loop {
            if buf.is_empty() {
                break;
            }
            if buf[0] == b'$' {
                if buf.len() < 4 {
                    break;
                }
                let len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
                if buf.len() < 4 + len {
                    break;
                }
                upstream.write_all(&buf[..4 + len])?;
                upstream.flush()?;
                buf.drain(..4 + len);
            } else if let Some(pos) = find_header_end(&buf) {
                let end = pos + 4;
                let out = inject_scale(&buf[..end], speed);
                upstream.write_all(&out)?;
                upstream.flush()?;
                buf.drain(..end);
            } else {
                break;
            }
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Añade `Scale: N` a un `PLAY` que no la traiga ya.
fn inject_scale(request: &[u8], speed: u32) -> Vec<u8> {
    let Some(pos) = find_header_end(request) else {
        return request.to_vec();
    };
    if !request.starts_with(b"PLAY ") || has_scale(&request[..pos]) {
        return request.to_vec();
    }

    let mut out = Vec::with_capacity(request.len() + 16);
    out.extend_from_slice(&request[..pos]);
    out.extend_from_slice(format!("\r\nScale: {speed}.0\r\n\r\n").as_bytes());
    out.extend_from_slice(&request[pos + 4..]);
    out
}

fn has_scale(head: &[u8]) -> bool {
    let lower = head.to_ascii_lowercase();
    lower.windows(8).any(|w| w == b"\r\nscale:")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAY: &[u8] = b"PLAY rtsp://127.0.0.1:9000/Streaming/tracks/101?starttime=20261214T010000Z&endtime=20261214T014500Z RTSP/1.0\r\n\
CSeq: 4\r\n\
Authorization: Digest username=\"admin\"\r\n\
Require: www.onvif.org/ver20/backchannel\r\n\
Session: 123456\r\n\r\n";

    #[test]
    fn adds_scale_before_blank_line() {
        let out = inject_scale(PLAY, 4);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Session: 123456\r\nScale: 4.0\r\n\r\n"));
        assert!(text.starts_with("PLAY "));
        assert_eq!(text.matches("Scale:").count(), 1);
    }

    #[test]
    fn keeps_existing_scale() {
        let mut with = PLAY.to_vec();
        let pos = find_header_end(&with).unwrap();
        with.splice(pos..pos, b"\r\nScale: 2.0".iter().copied());
        let out = inject_scale(&with, 8);
        assert_eq!(out, with);
    }

    #[test]
    fn ignores_other_requests_and_frames() {
        let options = b"OPTIONS rtsp://x RTSP/1.0\r\nCSeq: 9\r\n\r\n";
        assert_eq!(inject_scale(options, 8), options.to_vec());
        let frame = [b'$', 0, 0, 4, 1, 2, 3, 4];
        assert_eq!(inject_scale(&frame, 8), frame.to_vec());
    }

    #[test]
    fn finds_header_end() {
        assert_eq!(find_header_end(b"ABC\r\n\r\n"), Some(3));
        assert_eq!(find_header_end(b"ABC\r\n"), None);
    }

    #[test]
    fn normal_speed_needs_no_proxy() {
        assert!(start("127.0.0.1", 554, 1).unwrap().is_none());
    }
}
