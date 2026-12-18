//! Extractor mínimo de XML plano para las respuestas ISAPI.
//!
//! ISAPI devuelve XML con raíz y espacios de nombres variables
//! (`<DeviceInfo xmlns="...">`), así que preferimos recuperar pares
//! etiqueta/valor por posición en vez de depender de un modelo rígido.

use std::collections::BTreeMap;

/// Devuelve el nombre de una etiqueta de apertura (`<Tag attrs>` → `Tag`).
fn tag_name(opening: &str) -> &str {
    let inner = opening
        .trim_start_matches('<')
        .trim_end_matches('/')
        .trim();
    let end = inner
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(inner.len());
    &inner[..end]
}

/// Extrae el contenido de cada aparición de `<tag>...</tag>`.
pub fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    let open_marker = format!("<{tag}");
    let close_marker = format!("</{tag}>");

    while let Some(pos) = rest.find(&open_marker) {
        // La apertura debe terminar en '>' o '/>' (evita coincidir con <tags>)
        let after = &rest[pos + open_marker.len()..];
        let valid_open = match after.chars().next() {
            Some('>') | Some('/') => true,
            Some(c) => c.is_whitespace(),
            None => false,
        };
        if !valid_open {
            rest = after;
            continue;
        }
        let open_end = match after.find('>') {
            Some(i) => i,
            None => break,
        };
        // ¿Es autocierrante?  <tag/>
        if after[..open_end].ends_with('/') {
            out.push("");
            rest = &after[open_end + 1..];
            continue;
        }
        let body_start = &after[open_end + 1..];
        match body_start.find(&close_marker) {
            Some(end) => {
                out.push(&body_start[..end]);
                rest = &body_start[end + close_marker.len()..];
            }
            None => break,
        }
    }
    out
}

/// Convierte el contenido de un bloque en pares etiqueta → texto.
pub fn flat(block: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    fill(block, &mut map);
    map
}

/// Rellena `map` recorriendo el bloque y **descendiendo** en los hijos:
/// una etiqueta con contenido anidado no es un valor, es un contenedor.
fn fill(block: &str, map: &mut BTreeMap<String, String>) {
    let mut rest = block;

    while let Some(pos) = rest.find('<') {
        let after = &rest[pos..];
        if after.starts_with("</") {
            // Cierre sin apertura correspondiente: avanzar.
            rest = &after[1..];
            continue;
        }
        let open_end = match after.find('>') {
            Some(i) => i,
            None => break,
        };
        let self_closing = after[..open_end].ends_with('/');
        let name = tag_name(&after[..open_end]).to_string();
        if name.is_empty() {
            rest = &after[open_end + 1..];
            continue;
        }
        let body_start = &after[open_end + 1..];

        if self_closing {
            map.entry(name).or_default();
            rest = body_start;
            continue;
        }

        let close = format!("</{name}>");
        match body_start.find(&close) {
            Some(end) => {
                let body = &body_start[..end];
                if body.contains('<') {
                    // Contiene hijos: bajar un nivel en lugar de tratarlo como texto.
                    fill(body, map);
                } else {
                    let value = body.trim().to_string();
                    map.entry(name).or_insert(value);
                }
                rest = &body_start[end + close.len()..];
            }
            None => {
                // Sin cierre: saltar la etiqueta.
                rest = body_start;
            }
        }
    }
}

/// Lee la primera etiqueta presente entre varias candidatas.
pub fn pick(map: &BTreeMap<String, String>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| map.get(*k).filter(|v| !v.is_empty()).cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<DeviceInfo xmlns="http://www.hikvision.com/ver10/XMLSchema">
  <deviceName>Cámara Principal</deviceName>
  <model>DS-2CD2143G2-I</model>
  <serialNumber>123456789ABCD</serialNumber>
  <firmwareVersion>V5.7.18</firmwareVersion>
  <macAddress>aa:bb:cc:dd:ee:ff</macAddress>
</DeviceInfo>"#;

    #[test]
    fn extracts_flat_fields() {
        let m = flat(DEVICE);
        assert_eq!(pick(&m, &["model"]).as_deref(), Some("DS-2CD2143G2-I"));
        assert_eq!(
            pick(&m, &["serialNumber"]).as_deref(),
            Some("123456789ABCD")
        );
        assert_eq!(pick(&m, &["deviceName"]).as_deref(), Some("Cámara Principal"));
        assert_eq!(pick(&m, &["noExiste", "model"]).as_deref(), Some("DS-2CD2143G2-I"));
    }

    #[test]
    fn extracts_repeated_blocks() {
        let xml = r#"<VideoInputChannelList>
          <VideoInputChannel><id>1</id><name>Canal 1</name><enabled>true</enabled></VideoInputChannel>
          <VideoInputChannel><id>2</id><name>Canal 2</name><enabled>false</enabled></VideoInputChannel>
        </VideoInputChannelList>"#;
        let items = blocks(xml, "VideoInputChannel");
        assert_eq!(items.len(), 2);
        let first = flat(items[0]);
        assert_eq!(pick(&first, &["id"]).as_deref(), Some("1"));
        assert_eq!(pick(&first, &["name"]).as_deref(), Some("Canal 1"));
        let second = flat(items[1]);
        assert_eq!(pick(&second, &["id"]).as_deref(), Some("2"));
    }

    #[test]
    fn does_not_match_prefix_tags() {
        let xml = "<tags><tag>x</tag></tags>";
        assert_eq!(blocks(xml, "tag").len(), 1);
        assert_eq!(blocks(xml, "tags").len(), 1);
    }

    #[test]
    fn handles_self_closing_tags() {
        let xml = "<a><b/><c>1</c></a>";
        let m = flat(xml);
        assert_eq!(pick(&m, &["c"]).as_deref(), Some("1"));
    }
}
