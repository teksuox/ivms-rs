//! Búsqueda y reproducción de grabaciones del equipo (ISAPI).
//!
//! La búsqueda se hace con `POST /ISAPI/ContentMgmt/search` y devuelve un
//! `CMSearchResult` con los clips del intervalo pedido. El equipo etiqueta los
//! tiempos con `Z`, pero en este modelo **son hora local del NVR** (no UTC):
//! aquí no se convierten, solo se transportan tal cual.
//!
//! La reproducción usa el `playbackURI` que publica el equipo, pero no lo
//! reenviamos al navegador: el servidor reconstruye la URL RTSP con las
//! credenciales y las horas compactas (`YYYYMMDDThhmmssZ`).

use crate::error::{IvmsError, Result};
use crate::xmlflat;

/// Máximo de clips que se acumulan al paginar una búsqueda.
pub const MAX_CLIPS: usize = 500;
/// Resultados por página que se piden al equipo.
pub const PAGE_SIZE: u32 = 100;

/// Fecha y hora del NVR, sin zona horaria aplicada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NvrTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl NvrTime {
    /// Acepta `2026-12-14T03:00:00Z` y también con desfase (`…-03:00`).
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() < 19 {
            return None;
        }
        let (year, month, day) = valid_date(&s[0..10])?;
        if b[10] != b'T' && b[10] != b' ' {
            return None;
        }
        let hour = number(&s[11..13])?;
        if b[13] != b':' {
            return None;
        }
        let minute = number(&s[14..16])?;
        if b[16] != b':' {
            return None;
        }
        let second = number(&s[17..19])?;
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        Some(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        })
    }

    /// `YYYY-MM-DDTHH:MM:SSZ`
    pub fn iso(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// Formato que exige el RTSP de grabación: `YYYYMMDDThhmmssZ`.
    pub fn compact(&self) -> String {
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// Segundos transcurridos desde la medianoche.
    pub fn seconds(&self) -> u32 {
        self.hour * 3600 + self.minute * 60 + self.second
    }

    /// Misma fecha, otra hora del día.
    pub fn at_seconds(&self, secs: u32) -> Option<Self> {
        if secs >= 86_400 {
            return None;
        }
        Some(Self {
            hour: secs / 3600,
            minute: (secs % 3600) / 60,
            second: secs % 60,
            ..*self
        })
    }
}

/// Un clip de grabación del equipo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    /// Inicio tal como lo publica el NVR (`…Z`).
    pub start: String,
    /// Fin tal como lo publica el NVR.
    pub end: String,
    /// Segundos desde la medianoche del día del clip.
    pub start_sec: u32,
    pub end_sec: u32,
    /// Duración en segundos (puede cruzar la medianoche).
    pub duration: u32,
    pub codec: Option<String>,
    /// URI RTSP publicado por el equipo (con `&amp;` ya resuelto).
    pub playback_uri: Option<String>,
}

/// Respuesta de una página de búsqueda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    /// `OK`, `MORE`, `NO MATCHES`…
    pub status: String,
    /// Total de coincidencias que anuncia el equipo.
    pub total: u32,
    pub clips: Vec<Clip>,
}

impl SearchResult {
    pub fn has_more(&self) -> bool {
        self.status.eq_ignore_ascii_case("MORE")
    }
}

/// Valida `YYYY-MM-DD` y devuelve año, mes y día.
pub fn valid_date(s: &str) -> Option<(u32, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year = number(&s[0..4])?;
    let month = number(&s[5..7])?;
    let day = number(&s[8..10])?;
    if !(2000..=2099).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some((year, month, day))
}

/// Día siguiente (para pedir el intervalo `[00:00, 24:00)`).
pub fn next_date(year: u32, month: u32, day: u32) -> (u32, u32, u32) {
    let last = days_in_month(year, month);
    if day < last {
        (year, month, day + 1)
    } else if month < 12 {
        (year, month + 1, 1)
    } else {
        (year + 1, 1, 1)
    }
}

/// Intervalo de búsqueda de un día: `[date T00:00:00Z, día siguiente T00:00:00Z)`.
pub fn day_span(date: &str) -> Option<(String, String)> {
    let (y, m, d) = valid_date(date)?;
    let (ny, nm, nd) = next_date(y, m, d);
    Some((
        format!("{date}T00:00:00Z"),
        format!("{ny:04}-{nm:02}-{nd:02}T00:00:00Z"),
    ))
}

/// `date` con la hora del día indicada, en el formato que usa ISAPI.
pub fn iso_at(date: &str, seconds: u32) -> Option<String> {
    let (y, m, d) = valid_date(date)?;
    NvrTime {
        year: y,
        month: m,
        day: d,
        hour: 0,
        minute: 0,
        second: 0,
    }
    .at_seconds(seconds)
    .map(|t| t.iso())
}

/// Valida un intervalo de reproducción y lo devuelve en formato compacto.
///
/// Exige el mismo día y un máximo de 12 h para que una petición del navegador
/// no pueda convertirse en una ventana arbitraria.
pub fn playback_times(start: &str, end: &str) -> Option<(String, String)> {
    let a = NvrTime::parse(start)?;
    let b = NvrTime::parse(end)?;
    if (a.year, a.month, a.day) != (b.year, b.month, b.day) {
        return None;
    }
    let sa = a.seconds();
    let sb = b.seconds();
    if sb <= sa || sb - sa > 12 * 3600 {
        return None;
    }
    Some((a.compact(), b.compact()))
}

/// XML de una búsqueda.
///
/// `search_id` debe ser **único por búsqueda**: reutilizarlo entre canales
/// mezcla resultados en este firmware. Para paginar se mantiene el mismo ID y
/// se sube `searchResultPostion`.
pub fn search_xml(
    search_id: &str,
    track: u32,
    start: &str,
    end: &str,
    position: u32,
) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<CMSearchDescription>
  <searchID>{search_id}</searchID>
  <trackList><trackID>{track}</trackID></trackList>
  <timeSpanList>
    <timeSpan><startTime>{start}</startTime><endTime>{end}</endTime></timeSpan>
  </timeSpanList>
  <maxResults>{PAGE_SIZE}</maxResults>
  <searchResultPostion>{position}</searchResultPostion>
  <metadataList><metadataDescriptor>//recordType.meta.std-cgi.com</metadataDescriptor></metadataList>
</CMSearchDescription>"#
    )
}

/// XML de una descarga (`ContentMgmt/download`).
///
/// El equipo no acepta solo el intervalo: necesita el `playbackURI` completo
/// que publicó la búsqueda (lleva `name` y `size` del archivo). El `&` del URI
/// va escapado como exige el XML.
pub fn download_xml(playback_uri: &str) -> String {
    let uri = playback_uri
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<downloadRequest version="2.0" xmlns="http://www.hikvision.com/ver20/XMLSchema">
<playbackURI>{uri}</playbackURI>
</downloadRequest>"#
    )
}

/// Interpreta un `CMSearchResult` del equipo.
pub fn parse_search_result(body: &str) -> Result<SearchResult> {
    let trimmed = body.trim_start();
    if !trimmed.starts_with('<') {
        return Err(IvmsError::Parse {
            path: "/ISAPI/ContentMgmt/search".into(),
            detail: "respuesta vacía o que no es XML".into(),
        });
    }

    let map = xmlflat::flat(trimmed);
    let status = xmlflat::pick(&map, &["responseStatusStrg"]).unwrap_or_default();
    let total = xmlflat::pick(&map, &["numOfMatches"])
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);

    let mut clips = Vec::new();
    for block in xmlflat::blocks(trimmed, "searchMatchItem") {
        let m = xmlflat::flat(block);
        let (Some(start), Some(end)) = (
            xmlflat::pick(&m, &["startTime"]),
            xmlflat::pick(&m, &["endTime"]),
        ) else {
            continue;
        };
        let (Some(a), Some(b)) = (NvrTime::parse(&start), NvrTime::parse(&end)) else {
            continue;
        };

        let start_sec = a.seconds();
        let mut end_sec = b.seconds();
        if (b.year, b.month, b.day) > (a.year, a.month, a.day) {
            end_sec += 86_400;
        }
        end_sec = end_sec.min(86_400);
        if end_sec <= start_sec {
            continue;
        }

        clips.push(Clip {
            start,
            end,
            start_sec,
            end_sec,
            duration: end_sec - start_sec,
            codec: xmlflat::pick(&m, &["codecType"]),
            playback_uri: xmlflat::pick(&m, &["playbackURI"]).map(|s| unescape_xml(&s)),
        });
    }

    Ok(SearchResult {
        status,
        total,
        clips,
    })
}

fn number(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn leap_year(year: u32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Respuesta real de un DVR Hikvision (tres clips del canal 1).
    pub const REAL: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<CMSearchResult version="1.0" xmlns="http://www.hikvision.com/ver20/XMLSchema">
<searchID>{9a1f3c8e-1111-2222-3333-444455556666}</searchID>
<responseStatus>true</responseStatus>
<responseStatusStrg>OK</responseStatusStrg>
<numOfMatches>3</numOfMatches>
<matchList>
<searchMatchItem>
<sourceID>{48453234-3230-3630-3131-98df82cfb3d2}</sourceID>
<trackID>101</trackID>
<timeSpan>
<startTime>2026-12-14T03:00:00Z</startTime>
<endTime>2026-12-14T03:28:18Z</endTime>
</timeSpan>
<mediaSegmentDescriptor>
<contentType>video</contentType>
<codecType>H.264-BP</codecType>
<playbackURI>rtsp://192.168.1.64/Streaming/tracks/101/?starttime=20261214T030000Z&amp;endtime=20261214T032818Z&amp;name=00000000402000000&amp;size=1065786520</playbackURI>
</mediaSegmentDescriptor>
<metadataMatches>
<metadataDescriptor>recordType.meta.hikvision.com/timing</metadataDescriptor>
</metadataMatches>
</searchMatchItem>
<searchMatchItem>
<sourceID>{48453234-3230-3630-3131-98df82cfb3d2}</sourceID>
<trackID>101</trackID>
<timeSpan>
<startTime>2026-12-14T03:28:18Z</startTime>
<endTime>2026-12-14T06:46:41Z</endTime>
</timeSpan>
<mediaSegmentDescriptor>
<contentType>video</contentType>
<codecType>H.264-BP</codecType>
<playbackURI>rtsp://192.168.1.64/Streaming/tracks/101/?starttime=20261214T032818Z&amp;endtime=20261214T064641Z&amp;name=00000000366000000&amp;size=1065763252</playbackURI>
</mediaSegmentDescriptor>
</searchMatchItem>
<searchMatchItem>
<sourceID>{48453234-3230-3630-3131-98df82cfb3d2}</sourceID>
<trackID>101</trackID>
<timeSpan>
<startTime>2026-12-14T06:46:41Z</startTime>
<endTime>2026-12-14T09:15:50Z</endTime>
</timeSpan>
<mediaSegmentDescriptor>
<contentType>video</contentType>
<codecType>H.264-BP</codecType>
<playbackURI>rtsp://192.168.1.64/Streaming/tracks/101/?starttime=20261214T064641Z&amp;endtime=20261214T091550Z&amp;name=00000000374000000&amp;size=1065812144</playbackURI>
</mediaSegmentDescriptor>
</searchMatchItem>
</matchList>
</CMSearchResult>"#;

    #[test]
    fn parses_real_search_result() {
        let r = parse_search_result(REAL).unwrap();
        assert_eq!(r.status, "OK");
        assert_eq!(r.total, 3);
        assert_eq!(r.clips.len(), 3);

        let a = &r.clips[0];
        assert_eq!(a.start, "2026-12-14T03:00:00Z");
        assert_eq!(a.end, "2026-12-14T03:28:18Z");
        assert_eq!(a.start_sec, 3 * 3600);
        assert_eq!(a.end_sec, 3 * 3600 + 28 * 60 + 18);
        assert_eq!(a.duration, 28 * 60 + 18);
        assert_eq!(a.codec.as_deref(), Some("H.264-BP"));

        // `&amp;` se resuelve y la URI sigue siendo utilizable.
        let uri = a.playback_uri.as_deref().unwrap();
        assert!(uri.contains("starttime=20261214T030000Z&endtime=20261214T032818Z"));
        assert!(!uri.contains("&amp;"));
    }

    #[test]
    fn parses_no_matches() {
        let xml = r#"<CMSearchResult><responseStatusStrg>NO MATCHES</responseStatusStrg>
<numOfMatches>0</numOfMatches></CMSearchResult>"#;
        let r = parse_search_result(xml).unwrap();
        assert_eq!(r.status, "NO MATCHES");
        assert!(r.clips.is_empty());
        assert!(!r.has_more());
    }

    #[test]
    fn detects_more_pages() {
        let xml = format!(
            "<CMSearchResult><responseStatusStrg>MORE</responseStatusStrg><numOfMatches>63</numOfMatches>{}</CMSearchResult>",
            REAL.split("<matchList>").nth(1).unwrap()
        );
        let r = parse_search_result(&xml).unwrap();
        assert!(r.has_more());
        assert_eq!(r.clips.len(), 3);
    }

    #[test]
    fn rejects_non_xml() {
        assert!(parse_search_result("").is_err());
        assert!(parse_search_result("{\"a\":1}").is_err());
    }

    #[test]
    fn search_xml_has_unique_shape() {
        let xml = search_xml("abc-123", 901, "2026-12-14T00:00:00Z", "2026-12-15T00:00:00Z", 0);
        assert!(xml.contains("<searchID>abc-123</searchID>"));
        assert!(xml.contains("<trackID>901</trackID>"));
        assert!(xml.contains("<startTime>2026-12-14T00:00:00Z</startTime>"));
        assert!(xml.contains("<endTime>2026-12-15T00:00:00Z</endTime>"));
        assert!(xml.contains("<searchResultPostion>0</searchResultPostion>"));
        assert!(xml.contains("<maxResults>100</maxResults>"));
    }

    #[test]
    fn download_xml_escapes_uri() {
        let uri = "rtsp://192.168.1.64/Streaming/tracks/101/?starttime=20261214T030000Z\
                   &endtime=20261214T032818Z&name=00000000402000000&size=1065786520";
        let xml = download_xml(uri);
        assert!(xml.starts_with("<?xml"));
        assert!(xml.contains("<downloadRequest"));
        assert!(xml.contains("&amp;endtime="));
        assert!(!xml.contains("&endtime="));
        assert!(xml.contains("<playbackURI>rtsp://192.168.1.64/"));
    }

    #[test]
    fn validates_dates() {        assert_eq!(valid_date("2026-12-14"), Some((2026, 12, 14)));
        assert_eq!(valid_date("2024-02-29"), Some((2024, 2, 29)));
        assert_eq!(valid_date("2026-02-29"), None);
        assert_eq!(valid_date("2026-13-01"), None);
        assert_eq!(valid_date("2026-1-1"), None);
        assert_eq!(valid_date("hola"), None);
    }

    #[test]
    fn day_span_crosses_month_and_year() {
        assert_eq!(
            day_span("2026-12-31"),
            Some((
                "2026-12-31T00:00:00Z".into(),
                "2027-01-01T00:00:00Z".into()
            ))
        );
        assert_eq!(
            day_span("2024-02-29"),
            Some((
                "2024-02-29T00:00:00Z".into(),
                "2024-03-01T00:00:00Z".into()
            ))
        );
    }

    #[test]
    fn parses_and_formats_times() {
        let t = NvrTime::parse("2026-12-14T03:28:18Z").unwrap();
        assert_eq!(t.compact(), "20261214T032818Z");
        assert_eq!(t.iso(), "2026-12-14T03:28:18Z");
        assert_eq!(t.seconds(), 3 * 3600 + 28 * 60 + 18);

        // El desfase se ignora: son horas locales del equipo.
        let local = NvrTime::parse("2026-12-14T09:17:51-03:00").unwrap();
        assert_eq!(local.hour, 9);
        assert_eq!(local.compact(), "20261214T091751Z");

        assert_eq!(iso_at("2026-12-14", 3661).as_deref(), Some("2026-12-14T01:01:01Z"));
        assert!(iso_at("2026-12-14", 86_400).is_none());
        assert!(NvrTime::parse("2026-12-14T24:00:00Z").is_none());
    }

    #[test]
    fn validates_playback_range() {
        let ok = playback_times("2026-12-14T03:10:00Z", "2026-12-14T03:28:18Z");
        assert_eq!(
            ok,
            Some(("20261214T031000Z".into(), "20261214T032818Z".into()))
        );

        assert!(playback_times("2026-12-14T03:28:18Z", "2026-12-14T03:10:00Z").is_none());
        assert!(playback_times("2026-12-14T23:00:00Z", "2026-12-15T01:00:00Z").is_none());
        assert!(playback_times("2026-12-14T00:00:00Z", "2026-12-14T13:00:00Z").is_none());
        assert!(playback_times("basura", "2026-12-14T03:10:00Z").is_none());
    }
}
