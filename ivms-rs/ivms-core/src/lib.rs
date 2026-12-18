//! Cliente Rust para equipos de videovigilancia compatibles con ISAPI/RTSP
//! (arquitectura observada en iVMS-4200).
//!
//! El binario original habla con los equipos mediante:
//!
//! * **ISAPI sobre HTTP + autenticación Digest** (`CommunicationLayer.dll`,
//!   `Base.dll` con libcurl) — 887 endpoints inventariados.
//! * **RTSP + RTP** (`RTSPClientSync.dll`) para vídeo en vivo y reproducción.
//!
//! Este crate implementa ese canal principal de forma nativa en Rust, sin
//! depender de las SDK propietarias (`HCNetSDK`, `PlayCtrl`).

pub mod client;
pub mod digest;
pub mod error;
pub mod models;
pub mod mp4;
pub mod ps;
pub mod recordings;
pub mod rtsp;
pub mod rtsp_client;
pub mod xmlflat;

pub use client::{IsapiClient, DEFAULT_ISAPI_PORT, DEFAULT_RTSP_PORT};
pub use error::{IvmsError, Result};
pub use models::{Channel, DeviceInfo};
pub use mp4::{parse_sps, Mp4Muxer};
pub use ps::{Demuxer, Frame};
pub use recordings::{Clip, NvrTime, SearchResult};
pub use rtsp::{
    live_url, live_url_with_id, playback_url, playback_url_with_id, RtspStyle, StreamType,
};
