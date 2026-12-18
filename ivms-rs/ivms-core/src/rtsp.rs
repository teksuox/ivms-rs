//! Construcción de URLs RTSP.
//!
//! El cliente original usa varias plantillas (evidencia extraída de los binarios):
//!
//! * `NetStream.dll` → `rtsp://%s:%d/PSIA/streaming/channels/%d`
//! * `NetStream.dll` → `rtsp://%s:%d/PSIA/Streaming/channels/%d`
//! * `HCCore.dll`    → `rtsp://%s/ISAPI/Streaming/tracks/%d01/?starttime=%s&endtime=%s`
//! * `HCOTAPDCM.dll` → `rtsp://%s:%d/ISAPI/Streaming/tracks/%s?%s`
//!
//! Aquí implementamos los dos estilos principales de Hikvision: el moderno
//! `/Streaming/Channels/<id>` (ISAPI) y el heredado `/PSIA/Streaming/channels/<id>`.

/// Puerto RTSP por defecto.
pub const RTSP_PORT: u16 = 554;

/// Estilo de URL para la visualización en vivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtspStyle {
    /// `rtsp://…/Streaming/Channels/101` (ISAPI, actual)
    Isapi,
    /// `rtsp://…/PSIA/Streaming/channels/101` (heredado)
    Psia,
}

/// Tramo de stream: principal o secundario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamType {
    Main,
    Sub,
}

impl StreamType {
    /// Sufijo del identificador de canal: 101/102, 201/202…
    pub fn suffix(self) -> u32 {
        match self {
            StreamType::Main => 1,
            StreamType::Sub => 2,
        }
    }
}

/// Identificador ISAPI de stream para un canal (canal 1 → 101/102).
pub fn stream_id(channel: u32, stream: StreamType) -> u32 {
    channel * 100 + stream.suffix()
}

/// Escapa usuario y contraseña para incluirlas en la URL.
fn percent(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn authority(host: &str, user: Option<(&str, &str)>) -> String {
    match user {
        Some((u, p)) => format!("{}:{}@{}", percent(u), percent(p), host),
        None => host.to_string(),
    }
}

/// Ensambla la URL a partir del **identificador de stream ya calculado**
/// (`101`, `901`, `1001`…).
///
/// Útil cuando el equipo publicó sus stream IDs reales
/// (`streamingProxyChannelId`), que no siguen la convención `canal*100+n`.
pub fn live_url_with_id(
    host: &str,
    port: u16,
    id: u32,
    style: RtspStyle,
    credentials: Option<(&str, &str)>,
) -> String {
    let path = match style {
        RtspStyle::Isapi => format!("/Streaming/Channels/{id}"),
        RtspStyle::Psia => format!("/PSIA/Streaming/channels/{id}"),
    };
    format!(
        "rtsp://{}{}{}",
        authority(host, credentials),
        if port == RTSP_PORT {
            String::new()
        } else {
            format!(":{port}")
        },
        path
    )
}

/// URL de visualización en vivo: `rtsp://user:pass@ip:554/Streaming/Channels/101`.
pub fn live_url(
    host: &str,
    port: u16,
    channel: u32,
    stream: StreamType,
    style: RtspStyle,
    credentials: Option<(&str, &str)>,
) -> String {
    live_url_with_id(host, port, stream_id(channel, stream), style, credentials)
}

/// URL de reproducción de grabación (estilo ISAPI observado en `HCCore.dll`).
///
/// `start` y `end` van en el formato compacto del equipo
/// (`20261214T030000Z`), no en ISO 8601.
pub fn playback_url(
    host: &str,
    port: u16,
    channel: u32,
    stream: StreamType,
    start: &str,
    end: &str,
    credentials: Option<(&str, &str)>,
) -> String {
    playback_url_with_id(
        host,
        port,
        stream_id(channel, stream),
        start,
        end,
        credentials,
    )
}

/// Igual que [`playback_url`] pero con el **stream ID ya calculado**
/// (`901`, `1001`…), necesario para las cámaras IP del NVR.
pub fn playback_url_with_id(
    host: &str,
    port: u16,
    id: u32,
    start: &str,
    end: &str,
    credentials: Option<(&str, &str)>,
) -> String {
    let port_part = if port == RTSP_PORT {
        String::new()
    } else {
        format!(":{port}")
    };
    format!(
        "rtsp://{}{}/Streaming/tracks/{id}?starttime={start}&endtime={end}",
        authority(host, credentials),
        port_part
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_isapi_live_url() {
        assert_eq!(
            live_url("192.168.1.64", RTSP_PORT, 1, StreamType::Main, RtspStyle::Isapi, None),
            "rtsp://192.168.1.64/Streaming/Channels/101"
        );
        assert_eq!(
            live_url("192.168.1.64", RTSP_PORT, 3, StreamType::Sub, RtspStyle::Isapi, None),
            "rtsp://192.168.1.64/Streaming/Channels/302"
        );
    }

    #[test]
    fn builds_psia_live_url() {
        assert_eq!(
            live_url("cam", 554, 1, StreamType::Main, RtspStyle::Psia, None),
            "rtsp://cam/PSIA/Streaming/channels/101"
        );
    }

    /// Los stream IDs publicados por el equipo (901, 1001) no siguen la
    /// convención `canal*100+n`: hay que usarlos tal cual.
    #[test]
    fn builds_url_with_explicit_stream_id() {
        assert_eq!(
            live_url_with_id("192.168.1.64", RTSP_PORT, 901, RtspStyle::Isapi, None),
            "rtsp://192.168.1.64/Streaming/Channels/901"
        );
        assert_eq!(
            live_url_with_id(
                "192.168.1.64",
                RTSP_PORT,
                1001,
                RtspStyle::Isapi,
                Some(("admin", "secret"))
            ),
            "rtsp://admin:secret@192.168.1.64/Streaming/Channels/1001"
        );
    }

    #[test]
    fn embeds_credentials_escaped() {
        let url = live_url(
            "cam",
            RTSP_PORT,
            1,
            StreamType::Main,
            RtspStyle::Isapi,
            Some(("admin", "p@ss word")),
        );
        assert_eq!(
            url,
            "rtsp://admin:p%40ss%20word@cam/Streaming/Channels/101"
        );
    }

    #[test]
    fn builds_playback_url() {
        let url = playback_url(
            "cam",
            RTSP_PORT,
            2,
            StreamType::Main,
            "20261105T000000Z",
            "20261105T010000Z",
            None,
        );
        assert_eq!(
            url,
            "rtsp://cam/Streaming/tracks/201?starttime=20261105T000000Z&endtime=20261105T010000Z"
        );
    }

    /// Las cámaras IP usan su stream ID real (901, 1001) y credenciales.
    #[test]
    fn builds_playback_url_with_explicit_stream_id() {
        let url = playback_url_with_id(
            "192.168.1.64",
            RTSP_PORT,
            1001,
            "20261214T031000Z",
            "20261214T032818Z",
            Some(("admin", "p@ss")),
        );
        assert_eq!(
            url,
            "rtsp://admin:p%40ss@192.168.1.64/Streaming/tracks/1001?starttime=20261214T031000Z&endtime=20261214T032818Z"
        );
    }

    #[test]
    fn non_default_port_is_shown() {
        assert_eq!(
            live_url("cam", 8554, 1, StreamType::Main, RtspStyle::Isapi, None),
            "rtsp://cam:8554/Streaming/Channels/101"
        );
    }
}
