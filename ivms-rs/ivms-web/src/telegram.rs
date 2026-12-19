//! Avisos por Telegram (Bot API) con capturas anotadas.
//!
//! El token del bot se guarda cifrado con DPAPI en Windows (ver `cred.rs`) y
//! nunca se devuelve al navegador ni se escribe en el registro. Los errores
//! se resumen sin incluir la URL de la API, que contiene el token.

use reqwest::blocking::multipart::{Form, Part};
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::time::Duration;

pub struct Photo {
    pub filename: String,
    pub caption: Option<String>,
    pub bytes: Vec<u8>,
}

fn client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(25))
        .connect_timeout(Duration::from_secs(8))
        .user_agent("ivms-web/vision")
        .build()
        .map_err(|_| "no se pudo crear el cliente HTTP para Telegram".to_string())
}

/// Resume un error de red sin exponer la URL (que lleva el token del bot).
fn net_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "tiempo de espera agotado al conectar con Telegram".to_string()
    } else if e.is_connect() {
        "no se pudo conectar con api.telegram.org".to_string()
    } else if let Some(code) = e.status() {
        format!("Telegram respondió HTTP {code}")
    } else {
        "error de red al hablar con Telegram".to_string()
    }
}

/// Comprueba `ok` de la respuesta de Telegram y devuelve la descripción del
/// error si la API lo rechazó. Nunca deja pasar el token aunque un servidor
/// intermedio lo repita en el texto de error.
fn check_response(status: u16, text: &str, token: &str) -> Result<(), String> {
    let parsed: Option<Value> = serde_json::from_str(text).ok();
    if (200..300).contains(&status) {
        if parsed
            .as_ref()
            .and_then(|v| v.get("ok"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(());
        }
    }
    let desc = parsed
        .as_ref()
        .and_then(|v| v.get("description"))
        .and_then(Value::as_str)
        .unwrap_or("respuesta no válida");
    let mut desc = desc.chars().take(200).collect::<String>();
    let token = token.trim();
    if !token.is_empty() {
        desc = desc.replace(token, "***");
    }
    if status != 200 {
        desc = format!("HTTP {status}: {desc}");
    }
    Err(format!("Telegram: {desc}"))
}

fn jpeg_part(bytes: Vec<u8>, filename: &str) -> Result<Part, String> {
    Part::bytes(bytes)
        .file_name(filename.to_string())
        .mime_str("image/jpeg")
        .map_err(|_| "no se pudo preparar la imagen para Telegram".to_string())
}

/// Base de la Bot API. Permite apuntar a un servidor Bot API propio o a un
/// mock local con `IVMS_TELEGRAM_API`; por defecto, `https://api.telegram.org`.
fn api_base() -> String {
    std::env::var("IVMS_TELEGRAM_API")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://api.telegram.org".to_string())
}

/// Envía una o varias fotos. Con una foto usa `sendPhoto`; con varias,
/// `sendMediaGroup` para que lleguen como un único aviso con varias imágenes.
pub fn send_photos(token: &str, chat_id: &str, photos: &[Photo]) -> Result<usize, String> {
    send_photos_to(&api_base(), token, chat_id, photos)
}

fn send_photos_to(
    base: &str,
    token: &str,
    chat_id: &str,
    photos: &[Photo],
) -> Result<usize, String> {
    let token = token.trim();
    let chat_id = chat_id.trim();
    if token.is_empty() || chat_id.is_empty() {
        return Err("falta el token o el chat ID de Telegram".into());
    }
    if photos.is_empty() {
        return Err("no hay capturas que enviar".into());
    }
    let photos = if photos.len() > 10 {
        &photos[..10]
    } else {
        photos
    };
    let http = client()?;

    if photos.len() == 1 {
        let photo = &photos[0];
        let url = format!("{}/bot{token}/sendPhoto", base.trim_end_matches('/'));
        let mut form = Form::new().text("chat_id", chat_id.to_string());
        if let Some(caption) = &photo.caption {
            form = form.text("caption", caption.clone());
        }
        form = form.part(
            "photo",
            jpeg_part(photo.bytes.clone(), &photo.filename)?,
        );
        let res = http.post(&url).multipart(form).send().map_err(|e| net_error(&e))?;
        let status = res.status().as_u16();
        let text = res.text().unwrap_or_default();
        check_response(status, &text, token)?;
        return Ok(1);
    }

    let mut media: Vec<Value> = Vec::with_capacity(photos.len());
    let mut form = Form::new().text("chat_id", chat_id.to_string());
    for (i, photo) in photos.iter().enumerate() {
        let mut item = json!({
            "type": "photo",
            "media": format!("attach://photo{i}"),
        });
        if let Some(caption) = &photo.caption {
            item["caption"] = json!(caption);
        }
        media.push(item);
        form = form.part(
            format!("photo{i}"),
            jpeg_part(photo.bytes.clone(), &photo.filename)?,
        );
    }
    let media_json = Value::Array(media).to_string();
    form = form.text("media", media_json);

    let url = format!("{}/bot{token}/sendMediaGroup", base.trim_end_matches('/'));
    let res = http.post(&url).multipart(form).send().map_err(|e| net_error(&e))?;
    let status = res.status().as_u16();
    let text = res.text().unwrap_or_default();
    check_response(status, &text, token)?;
    Ok(photos.len())
}

/// Envía una imagen de prueba por el mismo camino multipart que los avisos.
pub fn send_test(token: &str, chat_id: &str) -> Result<(), String> {
    // Imagen pequeña para comprobar que la subida de fotos funciona.
    let mut img = image::RgbImage::from_pixel(480, 140, image::Rgb([15, 23, 42]));
    for y in 0..140u32 {
        for x in 0..480u32 {
            if y < 6 || y >= 134 || x < 6 || x >= 474 {
                img.put_pixel(x, y, image::Rgb([63, 185, 80]));
            }
        }
    }
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 86);
    enc.encode_image(&img)
        .map_err(|e| format!("no se pudo generar la imagen de prueba: {e}"))?;
    let photo = Photo {
        filename: "ivms-web-prueba.jpg".into(),
        caption: Some("✅ ivms-web: aviso de prueba de Telegram correcto.".into()),
        bytes: out,
    };
    send_photos(token, chat_id, &[photo]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    struct Captured {
        path: String,
        body: Vec<u8>,
    }

    /// Servidor HTTP de un solo uso que captura la petición y responde con
    /// el código y cuerpo indicados.
    fn mock_server(status: u16, response_body: &'static str) -> (String, thread::JoinHandle<Captured>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end;
            loop {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    panic!("conexión cerrada antes de las cabeceras");
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
            }
            let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
            let first = headers.lines().next().unwrap_or_default().to_string();
            let path = first.split_whitespace().nth(1).unwrap_or_default().to_string();
            let content_len = headers
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.eq_ignore_ascii_case("content-length") {
                        v.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            let mut body = buf[header_end..].to_vec();
            while body.len() < content_len {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&tmp[..n]);
            }
            body.truncate(content_len);
            let reason = if status == 200 { "OK" } else { "Error" };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
            Captured { path, body }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn single_photo_uses_send_photo_multipart() {
        let (base, srv) =
            mock_server(200, r#"{"ok":true,"result":{"message_id":1}}"#);
        let photo = Photo {
            filename: "cam-1.jpg".into(),
            caption: Some("Persona detectada".into()),
            bytes: vec![0xff, 0xd8, 0xff, 0xe0, 1, 2, 3, 0xff, 0xd9],
        };
        let n = send_photos_to(&base, "TOKEN123", "98765", &[photo]).unwrap();
        assert_eq!(n, 1);
        let cap = srv.join().unwrap();
        assert!(cap.path.contains("/botTOKEN123/sendPhoto"), "{}", cap.path);
        let body = String::from_utf8_lossy(&cap.body);
        let lower = body.to_ascii_lowercase();
        assert!(body.contains("name=\"chat_id\""));
        assert!(body.contains("98765"));
        assert!(body.contains("name=\"caption\""));
        assert!(body.contains("Persona detectada"));
        assert!(body.contains("name=\"photo\""));
        assert!(body.contains("filename=\"cam-1.jpg\""));
        assert!(lower.contains("content-type: image/jpeg"), "{lower}");
        assert!(cap.body.windows(4).any(|w| w == [0xff, 0xd8, 0xff, 0xe0]));
    }

    #[test]
    fn several_photos_use_send_media_group() {
        let (base, srv) = mock_server(200, r#"{"ok":true,"result":[]}"#);
        let photos = vec![
            Photo {
                filename: "cam-1.jpg".into(),
                caption: Some("2 cámaras".into()),
                bytes: vec![0xff, 0xd8, 0xff, 0xd9],
            },
            Photo {
                filename: "cam-2.jpg".into(),
                caption: None,
                bytes: vec![0xff, 0xd8, 0xff, 0xe0, 0xff, 0xd9],
            },
        ];
        let n = send_photos_to(&base, "TOKEN123", "98765", &photos).unwrap();
        assert_eq!(n, 2);
        let cap = srv.join().unwrap();
        assert!(cap.path.contains("/botTOKEN123/sendMediaGroup"), "{}", cap.path);
        let body = String::from_utf8_lossy(&cap.body);
        assert!(body.contains("name=\"photo0\""));
        assert!(body.contains("name=\"photo1\""));
        assert!(body.contains("filename=\"cam-2.jpg\""));
        assert!(body.contains("name=\"media\""));
        assert!(body.contains("attach://photo0"));
        assert!(body.contains("attach://photo1"));
        assert!(body.contains("caption"));
        assert!(body.contains("2 c"));
    }

    #[test]
    fn api_error_does_not_leak_token() {
        let (base, srv) = mock_server(
            401,
            r#"{"ok":false,"error_code":401,"description":"Unauthorized: SECRET_TOKEN_XYZ"}"#,
        );
        let photo = Photo {
            filename: "cam-1.jpg".into(),
            caption: None,
            bytes: vec![0xff, 0xd8, 0xff, 0xd9],
        };
        let err = send_photos_to(&base, "SECRET_TOKEN_XYZ", "98765", &[photo]).unwrap_err();
        let _ = srv.join().unwrap();
        assert!(err.contains("401"), "{err}");
        assert!(err.contains("Unauthorized"), "{err}");
        assert!(err.contains("***"), "{err}");
        assert!(!err.contains("SECRET_TOKEN_XYZ"), "{err}");
        assert!(!err.contains(&base), "{err}");
    }
}
