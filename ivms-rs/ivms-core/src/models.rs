//! Modelos de datos y sus parseadores tolerantes (XML o JSON).
//!
//! ISAPI devuelve XML por defecto y JSON cuando el equipo lo soporta
//! (`?format=json` o cabecera `Accept: application/json`). El cliente original
//! usa ambos (`TParseJSONStr<...>` junto a endpoints `?format=json`), así que
//! aquí aceptamos cualquiera de los dos formatos.

use crate::error::{IvmsError, Result};
use crate::xmlflat;
use serde_json::Value;

/// Escalar JSON a texto (cadenas, números y booleanos).
fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Primer valor no vacío entre varias claves candidatas.
fn json_pick(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(scalar))
        .filter(|s| !s.is_empty())
}

/// Detecta el formato de la respuesta y devuelve un mapa etiqueta→valor.
fn to_map(body: &str, path: &str) -> Result<std::collections::BTreeMap<String, String>> {
    let trimmed = body.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let value: Value = serde_json::from_str(trimmed).map_err(|e| IvmsError::Parse {
            path: path.to_string(),
            detail: format!("JSON inválido: {e}"),
        })?;
        let obj = match &value {
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        },
                    )
                })
                .collect(),
            _ => Default::default(),
        };
        Ok(obj)
    } else if trimmed.starts_with('<') {
        Ok(xmlflat::flat(trimmed))
    } else {
        Err(IvmsError::Parse {
            path: path.to_string(),
            detail: "ni XML ni JSON".into(),
        })
    }
}

/// Identidad del equipo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub device_name: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub firmware_version: Option<String>,
    pub hardware_version: Option<String>,
    pub mac_address: Option<String>,
    pub device_id: Option<String>,
    pub channel_num: Option<String>,
}

impl DeviceInfo {
    pub fn from_body(body: &str, path: &str) -> Result<Self> {
        let map = to_map(body, path)?;
        let pick = |keys: &[&str]| xmlflat::pick(&map, keys);

        Ok(Self {
            device_name: pick(&["deviceName", "DeviceName", "name"]),
            model: pick(&["model", "Model", "deviceModel"]),
            serial_number: pick(&["serialNumber", "SerialNumber", "serialNo"]),
            firmware_version: pick(&["firmwareVersion", "FirmwareVersion", "fwVersion"]),
            hardware_version: pick(&["hardwareVersion", "HardwareVersion"]),
            mac_address: pick(&["macAddress", "MacAddress", "mac"]),
            device_id: pick(&["deviceId", "DeviceID", "deviceID"]),
            channel_num: pick(&["channelNum", "ChannelNum", "videoOutputChannelNum"]),
        })
    }
}

/// Un canal de vídeo del equipo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub id: String,
    pub name: Option<String>,
    pub enabled: bool,
    pub resolution: Option<String>,
    /// Dirección IP de la cámara (solo canales IP / `InputProxy`).
    pub ip: Option<String>,
    /// `online` del estado `InputProxy` (las cámaras IP); `None` en analógicos.
    pub online: Option<bool>,
    /// `chanDetectResult` del estado (`connect`, …).
    pub status: Option<String>,
    /// Stream IDs reales publicados por el equipo (p. ej. 901 y 902).
    pub stream_ids: Vec<u32>,
}

impl Channel {
    /// ¿Tiene vídeo ahora mismo?
    ///
    /// Analógico: se fija en `videoInputEnabled` y en que la resolución no diga
    /// `NO VIDEO`. IP: en `online` + `chanDetectResult == connect`.
    pub fn has_video(&self) -> bool {
        if !self.enabled {
            return false;
        }
        if let Some(res) = &self.resolution {
            if res.eq_ignore_ascii_case("NO VIDEO") {
                return false;
            }
        }
        if let Some(online) = self.online {
            if !online {
                return false;
            }
        }
        if let Some(status) = &self.status {
            if !status.eq_ignore_ascii_case("connect") {
                return false;
            }
        }
        true
    }
}

impl Channel {
    /// Identificador ISAPI del stream: `101` = canal 1 principal, `102` = secundario.
    ///
    /// Si el equipo publicó sus stream IDs reales (`streamingProxyChannelId`)
    /// se usan esos; si no, se calculan por convención.
    pub fn stream_id(&self, sub_stream: bool) -> Option<u32> {
        let slot = if sub_stream { 1 } else { 0 };
        if let Some(real) = self.stream_ids.get(slot) {
            return Some(*real);
        }
        let base: u32 = self.id.parse().ok()?;
        Some(if sub_stream { base * 100 + 2 } else { base * 100 + 1 })
    }
}

/// Combina el estado `InputProxyChannelStatus` en la lista de cámaras IP.
///
/// Aporta `online`, `chanDetectResult` y los stream IDs reales de cada cámara.
pub fn merge_ip_status(channels: &mut [Channel], status_body: &str) {
    for block in xmlflat::blocks(status_body, "InputProxyChannelStatus") {
        let m = xmlflat::flat(block);
        let Some(id) = xmlflat::pick(&m, &["id"]) else {
            continue;
        };
        let Some(ch) = channels.iter_mut().find(|c| c.id == id) else {
            continue;
        };
        ch.online = xmlflat::pick(&m, &["online"]).map(|v| v.eq_ignore_ascii_case("true"));
        ch.status = xmlflat::pick(&m, &["chanDetectResult"]);
        ch.stream_ids = xmlflat::blocks(block, "streamingProxyChannelId")
            .into_iter()
            .filter_map(|s| s.parse::<u32>().ok())
            .collect();
    }
}

/// Claves habituales de "canal activo". El DVR de prueba (equipo Hikvision)
/// usa `videoInputEnabled`, las cámaras IP modernas `enabled`.
const ENABLED_KEYS: &[&str] = &["enabled", "isEnabled", "videoInputEnabled"];

/// Claves habituales de resolución. Este DVR la publica como `resDesc`
/// (p. ej. `HD720P25`).
const RESOLUTION_KEYS: &[&str] = &["resolution", "videoResolution", "resDesc"];

fn boolish(v: Option<&str>) -> bool {
    matches!(v, Some("true") | Some("1") | Some("TRUE") | Some("yes"))
}

fn json_items(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(a) => a.clone(),
        Value::Object(map) => {
            // Formas habituales: {"VideoInputChannel":[...]}, {"data":[...]}
            for key in ["VideoInputChannel", "channels", "data", "list", "ChannelList"] {
                if let Some(v) = map.get(key) {
                    if let Value::Array(a) = v {
                        return a.clone();
                    }
                }
            }
            map.values()
                .find(|v| v.is_array())
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Extrae la lista de canales de cualquier respuesta ISAPI aceptable.
pub fn channels_from_body(body: &str, path: &str) -> Result<Vec<Channel>> {
    let trimmed = body.trim_start();

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let value: Value = serde_json::from_str(trimmed).map_err(|e| IvmsError::Parse {
            path: path.to_string(),
            detail: format!("JSON inválido: {e}"),
        })?;
        return Ok(json_items(&value)
            .into_iter()
            .filter_map(|item| {
                let id = json_pick(&item, &["id", "channelID", "channelId"])?
                    .parse::<u32>()
                    .ok()?
                    .to_string();
                Some(Channel {
                    id,
                    name: json_pick(&item, &["name", "channelName"]),
                    enabled: json_pick(&item, ENABLED_KEYS)
                        .map(|v| boolish(Some(v.as_str())))
                        .unwrap_or(true),
                    resolution: json_pick(&item, RESOLUTION_KEYS),
                    ip: json_pick(&item, &["ipAddress", "ip"]),
                    online: json_pick(&item, &["online"])
                        .map(|v| v.eq_ignore_ascii_case("true")),
                    status: json_pick(&item, &["chanDetectResult", "status"]),
                    stream_ids: Vec::new(),
                })
            })
            .collect());
    }

    if !trimmed.starts_with('<') {
        return Err(IvmsError::Parse {
            path: path.to_string(),
            detail: "ni XML ni JSON".into(),
        });
    }

    // XML: buscamos el bloque repetible más probable.
    for tag in [
        "VideoInputChannel",
        "VideoChannel",
        "Channel",
        "InputProxyChannel",
        "MonitoringChannel",
    ] {
        let items = xmlflat::blocks(trimmed, tag);
        if items.is_empty() {
            continue;
        }
        let channels = items
            .iter()
            .filter_map(|item| {
                let m = xmlflat::flat(item);
                let id = xmlflat::pick(&m, &["id", "channelID", "channelId"])?
                    .parse::<u32>()
                    .ok()?
                    .to_string();
                Some(Channel {
                    id,
                    name: xmlflat::pick(&m, &["name", "channelName"]),
                    enabled: xmlflat::pick(&m, ENABLED_KEYS)
                        .map(|v| boolish(Some(v.as_str())))
                        .unwrap_or(true),
                    resolution: xmlflat::pick(&m, RESOLUTION_KEYS),
                    // En `InputProxy` la IP vive dentro de
                    // `sourceInputPortDescriptor`; `flat` ya desciende ahí.
                    ip: xmlflat::pick(&m, &["ipAddress", "ip"]),
                    online: xmlflat::pick(&m, &["online"])
                        .map(|v| v.eq_ignore_ascii_case("true")),
                    status: xmlflat::pick(&m, &["chanDetectResult", "status"]),
                    stream_ids: Vec::new(),
                })
            })
            .collect::<Vec<_>>();
        if !channels.is_empty() {
            return Ok(channels);
        }
    }

    Err(IvmsError::Parse {
        path: path.to_string(),
        detail: "no se encontró ningún canal en la respuesta".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xml_device_info() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<DeviceInfo xmlns="http://www.hikvision.com/ver10/XMLSchema">
  <deviceName>Recepción</deviceName>
  <model>DS-7608NI-I2/8P</model>
  <serialNumber>0123456789</serialNumber>
  <firmwareVersion>V4.30.0</firmwareVersion>
  <macAddress>11:22:33:44:55:66</macAddress>
</DeviceInfo>"#;
        let d = DeviceInfo::from_body(xml, "/ISAPI/System/deviceInfo").unwrap();
        assert_eq!(d.device_name.as_deref(), Some("Recepción"));
        assert_eq!(d.model.as_deref(), Some("DS-7608NI-I2/8P"));
        assert_eq!(d.serial_number.as_deref(), Some("0123456789"));
    }

    #[test]
    fn parses_json_device_info() {
        let json = r#"{"deviceName":"Cam 1","model":"DS-2CD2043G2-I","serialNumber":"ABC123","firmwareVersion":"V5.7.18"}"#;
        let d = DeviceInfo::from_body(json, "/ISAPI/System/deviceInfo").unwrap();
        assert_eq!(d.model.as_deref(), Some("DS-2CD2043G2-I"));
        assert_eq!(d.serial_number.as_deref(), Some("ABC123"));
    }

    #[test]
    fn parses_xml_channels() {
        let xml = r#"<VideoInputChannelList>
  <VideoInputChannel><id>1</id><name>Parking</name><enabled>true</enabled></VideoInputChannel>
  <VideoInputChannel><id>2</id><name>Entrada</name><enabled>false</enabled></VideoInputChannel>
</VideoInputChannelList>"#;
        let ch = channels_from_body(xml, "/ISAPI/System/Video/inputs/channels").unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].name.as_deref(), Some("Parking"));
        assert_eq!(ch[1].enabled, false);
        assert_eq!(ch[0].stream_id(false), Some(101));
        assert_eq!(ch[0].stream_id(true), Some(102));
    }

    #[test]
    fn parses_dvr_channel_fields() {
        // Forma real devuelta por el DVR de prueba (Hikvision DVR): usa
        // `videoInputEnabled` y `resDesc` en lugar de `enabled`/`resolution`.
        let xml = r#"<VideoInputChannelList version="1.0" xmlns="http://www.hikvision.com/ver20/XMLSchema">
<VideoInputChannel version="1.0"><id>1</id><inputPort>1</inputPort>
<videoInputEnabled>true</videoInputEnabled><name>Camera 01</name>
<videoFormat>PAL</videoFormat><resDesc>HD720P25</resDesc></VideoInputChannel>
<VideoInputChannel version="1.0"><id>2</id><inputPort>2</inputPort>
<videoInputEnabled>false</videoInputEnabled><name>Camera 02</name>
<resDesc>HD720P25</resDesc></VideoInputChannel>
</VideoInputChannelList>"#;
        let ch = channels_from_body(xml, "/ISAPI/System/Video/inputs/channels").unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].name.as_deref(), Some("Camera 01"));
        assert_eq!(ch[0].resolution.as_deref(), Some("HD720P25"));
        assert!(ch[0].enabled);
        assert!(!ch[1].enabled);
        assert_eq!(ch[0].stream_id(false), Some(101));
    }

    /// Respuesta real del NVR con las 2 cámaras IP conectadas.
    #[test]
    fn parses_input_proxy_ip_cameras() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8" ?>
<InputProxyChannelList version="1.0" xmlns="http://www.hikvision.com/ver20/XMLSchema" size="0">
<InputProxyChannel version="1.0" xmlns="http://www.hikvision.com/ver20/XMLSchema">
<id>9</id>
<name>Camera 09</name>
<sourceInputPortDescriptor>
<proxyProtocol>HIKVISION</proxyProtocol>
<addressingFormatType>ipaddress</addressingFormatType>
<ipAddress>192.168.1.65</ipAddress>
<managePortNo>8000</managePortNo>
<srcInputPort>1</srcInputPort>
<userName>operator</userName>
<streamType>auto</streamType>
<deviceID></deviceID>
</sourceInputPortDescriptor>
<enableTiming>true</enableTiming>
</InputProxyChannel>
<InputProxyChannel version="1.0" xmlns="http://www.hikvision.com/ver20/XMLSchema">
<id>10</id>
<name>Camera 01</name>
<sourceInputPortDescriptor>
<proxyProtocol>HIKVISION</proxyProtocol>
<ipAddress>192.168.1.66</ipAddress>
<managePortNo>8000</managePortNo>
<userName>admin</userName>
</sourceInputPortDescriptor>
<enableAnr>false</enableAnr>
<enableTiming>true</enableTiming>
</InputProxyChannel>
</InputProxyChannelList>"#;
        let ch = channels_from_body(xml, "/ISAPI/ContentMgmt/InputProxy/channels/").unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].id, "9");
        assert_eq!(ch[0].name.as_deref(), Some("Camera 09"));
        assert_eq!(ch[0].ip.as_deref(), Some("192.168.1.65"));
        assert_eq!(ch[1].id, "10");
        assert_eq!(ch[1].ip.as_deref(), Some("192.168.1.66"));
        // No debe confundir `InputProxyChannel` con el genérico `Channel`.
        assert_eq!(ch[0].stream_id(false), Some(901));
    }

    /// El estado aporta `online`, `chanDetectResult` y los stream IDs reales.
    #[test]
    fn merges_ip_status() {
        let mut channels = vec![Channel {
            id: "9".into(),
            name: Some("Camera 09".into()),
            enabled: true,
            resolution: None,
            ip: Some("192.168.1.65".into()),
            online: None,
            status: None,
            stream_ids: Vec::new(),
        }];
        let status = r#"<InputProxyChannelStatusList>
<InputProxyChannelStatus version="1.0">
<id>9</id>
<sourceInputPortDescriptor><ipAddress>192.168.1.65</ipAddress></sourceInputPortDescriptor>
<online>true</online>
<streamingProxyChannelIdList>
<streamingProxyChannelId>901</streamingProxyChannelId>
<streamingProxyChannelId>902</streamingProxyChannelId>
</streamingProxyChannelIdList>
<chanDetectResult>connect</chanDetectResult>
</InputProxyChannelStatus>
</InputProxyChannelStatusList>"#;
        merge_ip_status(&mut channels, status);

        assert_eq!(channels[0].online, Some(true));
        assert_eq!(channels[0].status.as_deref(), Some("connect"));
        assert_eq!(channels[0].stream_ids, vec![901, 902]);
        assert!(channels[0].has_video());
        // Se usan los IDs reales, no los calculados.
        assert_eq!(channels[0].stream_id(false), Some(901));
        assert_eq!(channels[0].stream_id(true), Some(902));
    }

    /// Cámaras sin vídeo: `resDesc = NO VIDEO` o desconectadas.
    #[test]
    fn detects_channels_without_video() {
        let xml = r#"<VideoInputChannelList>
<VideoInputChannel><id>5</id><videoInputEnabled>true</videoInputEnabled>
<name>Camera 05</name><resDesc>NO VIDEO</resDesc></VideoInputChannel>
<VideoInputChannel><id>1</id><videoInputEnabled>true</videoInputEnabled>
<name>Camera 01</name><resDesc>HD720P25</resDesc></VideoInputChannel>
<VideoInputChannel><id>2</id><videoInputEnabled>false</videoInputEnabled>
<name>Camera 02</name><resDesc>HD720P25</resDesc></VideoInputChannel>
</VideoInputChannelList>"#;
        let ch = channels_from_body(xml, "/x").unwrap();
        assert!(!ch[0].has_video(), "resDesc NO VIDEO no debe tener vídeo");
        assert!(ch[1].has_video());
        assert!(!ch[2].has_video(), "canal deshabilitado no debe tener vídeo");

        // IP desconectada
        let offline = Channel {
            id: "10".into(),
            name: None,
            enabled: true,
            resolution: None,
            ip: Some("192.168.1.66".into()),
            online: Some(false),
            status: Some("disconnect".into()),
            stream_ids: vec![1001, 1002],
        };
        assert!(!offline.has_video());
    }

    #[test]
    fn parses_json_channels_wrapped() {
        let json = r#"{"VideoInputChannel":[{"id":1,"name":"A","enabled":true},{"id":2,"name":"B","enabled":true}]}"#;
        let ch = channels_from_body(json, "/x").unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[1].id, "2");
    }

    #[test]
    fn rejects_garbage() {
        assert!(DeviceInfo::from_body("hola", "/x").is_err());
        assert!(channels_from_body("", "/x").is_err());
    }
}
