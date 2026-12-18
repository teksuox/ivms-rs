//! Relay autenticado del WebSocket de go2rtc (modo LAN/VPN).
//!
//! `go2rtc` escucha siempre en `127.0.0.1`, así que el navegador de otro equipo
//! no puede conectar con él directamente. Cuando el panel escucha en la red,
//! este relay acepta la conexión, exige la cookie de sesión firmada y solo
//! entonces reenvía los bytes a go2rtc, incluido el `Upgrade` a WebSocket.
//!
//! No es un proxy abierto: únicamente reenvía rutas `<base>/api/ws`.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::auth::{self, Auth};

/// Cabecera máxima que se acepta antes de decidir (WebSocket handshake).
const MAX_HEAD: usize = 16 * 1024;

/// Intenta escuchar en `first_port` y los siguientes hasta 20.
pub fn start(listen: &str, first_port: u16, target: u16, base: &str, auth: Arc<Mutex<Auth>>) -> Option<u16> {
    let mut listener = None;
    for port in first_port..first_port.saturating_add(20) {
        if let Ok(l) = TcpListener::bind((listen, port)) {
            listener = Some((l, port));
            break;
        }
    }
    let (listener, port) = listener?;

    let prefix = format!("{base}/api/ws");
    thread::spawn(move || {
        for connection in listener.incoming() {
            let Ok(stream) = connection else {
                continue;
            };
            let auth = Arc::clone(&auth);
            let prefix = prefix.clone();
            thread::spawn(move || handle(stream, target, &prefix, auth));
        }
    });

    Some(port)
}

fn handle(mut client: TcpStream, target: u16, prefix: &str, auth: Arc<Mutex<Auth>>) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = client.set_nodelay(true);

    // Lee la cabecera de la petición, sin pasar del límite.
    let mut head = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    loop {
        match client.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                head.extend_from_slice(&chunk[..n]);
                if head.windows(4).any(|w| w == b"\r\n\r\n") || head.len() > MAX_HEAD {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    if head.len() > MAX_HEAD {
        reject(&mut client, 431, "cabecera demasiado grande");
        return;
    }

    let text = String::from_utf8_lossy(&head);
    let mut lines = text.split("\r\n");
    let request = lines.next().unwrap_or("");
    let path = request.split_whitespace().nth(1).unwrap_or("");

    // Solo el WebSocket de go2rtc, no un proxy general.
    if !path.starts_with(prefix) {
        reject(&mut client, 404, "no encontrado");
        return;
    }

    let mut cookie = None;
    let mut upgrade = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("cookie") && cookie.is_none() {
            cookie = auth::cookie(value, auth::COOKIE).map(String::from);
        } else if name.eq_ignore_ascii_case("upgrade") {
            upgrade = value.trim().eq_ignore_ascii_case("websocket");
        }
    }

    let valid = upgrade
        && cookie
            .as_deref()
            .map(|t| auth.lock().map(|a| a.check(t)).unwrap_or(false))
            .unwrap_or(false);
    if !valid {
        reject(&mut client, 401, "sesión no válida");
        return;
    }

    let Ok(mut server) = TcpStream::connect(("127.0.0.1", target)) else {
        reject(&mut client, 502, "go2rtc no disponible");
        return;
    };
    let _ = client.set_read_timeout(None);
    let _ = client.set_write_timeout(None);
    let _ = server.set_nodelay(true);

    if server.write_all(&head).is_err() {
        return;
    }
    pipe(client, server);
}

/// Copia bidireccional hasta que uno de los dos extremos cierra.
fn pipe(client: TcpStream, mut server: TcpStream) {
    let (Ok(mut client_read), Ok(mut server_read)) = (client.try_clone(), server.try_clone()) else {
        return;
    };
    let mut client_write = client;

    let upstream = thread::spawn(move || {
        let _ = std::io::copy(&mut server_read, &mut client_write);
        let _ = client_write.shutdown(Shutdown::Both);
    });

    let _ = std::io::copy(&mut client_read, &mut server);
    let _ = server.shutdown(Shutdown::Both);
    let _ = upstream.join();
}

fn reject(client: &mut TcpStream, code: u16, text: &str) {
    let reason = match code {
        401 => "Unauthorized",
        404 => "Not Found",
        431 => "Request Header Fields Too Large",
        _ => "Bad Gateway",
    };
    let body = format!("{text}\n");
    let response = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = client.write_all(response.as_bytes());
    let _ = client.flush();
    let _ = client.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Upstream falso: contesta al handshake como go2rtc y cierra.
    fn fake_upstream() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("puerto libre");
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for connection in listener.incoming().take(4) {
                let Ok(mut stream) = connection else {
                    continue;
                };
                let mut head = Vec::new();
                let mut buf = [0u8; 512];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            head.extend_from_slice(&buf[..n]);
                            if head.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                      Connection: Upgrade\r\n\r\n",
                );
            }
        });
        port
    }

    fn store() -> (Arc<Mutex<Auth>>, String) {
        let dir = std::env::temp_dir().join(format!("ivms-relay-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("auth.json");
        let _ = fs::remove_file(&path);
        let mut a = Auth::load(path);
        a.set_password("clave-larga-3").expect("contraseña válida");
        let token = a.issue();
        (Arc::new(Mutex::new(a)), token)
    }

    fn handshake(port: u16, path: &str, cookie: Option<&str>) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("relay escucha");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n"
        );
        if let Some(token) = cookie {
            request.push_str(&format!("Cookie: ivms_sid={token}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out);
        out
    }

    #[test]
    fn relay_requires_a_valid_session() {
        let upstream = fake_upstream();
        let (auth, token) = store();
        let port = start("127.0.0.1", 24000, upstream, "/tok", auth).expect("relay iniciado");

        let denied = handshake(port, "/tok/api/ws?src=cam1", None);
        assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");

        let forged = handshake(port, "/tok/api/ws?src=cam1", Some("v1.1.2"));
        assert!(forged.starts_with("HTTP/1.1 401"), "{forged}");

        let allowed = handshake(port, "/tok/api/ws?src=cam1", Some(&token));
        assert!(allowed.starts_with("HTTP/1.1 101"), "{allowed}");

        let outside = handshake(port, "/otro/api/ws", Some(&token));
        assert!(outside.starts_with("HTTP/1.1 404"), "{outside}");
    }
}
