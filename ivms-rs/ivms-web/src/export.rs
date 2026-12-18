//! Guardado de grabaciones en MP4, como el "Descargar" de iVMS-4200.
//!
//! Se reproduce el intervalo por **RTSP a 8×** (el equipo busca de verdad: el
//! flujo empieza en la hora pedida, no al principio del clip) y se empaqueta
//! en fMP4 al vuelo. El navegador recibe el archivo mientras se genera: no hay
//! temporales en disco ni esperas al final.
//!
//! Si el equipo no ofrece RTSP, queda el camino de emergencia por
//! `ContentMgmt/download`: entrega **MPEG-PS del clip completo** (ignora el
//! intervalo del `playbackURI`), así que hay que leer y descartar todo el
//! pre-roll antes del primer fotograma.
//!
//! El recorte empieza en el primer IDR del intervalo (el NVR inserta uno por
//! segundo) y descarta todo lo anterior, igual que hace iVMS-4200.

use ivms_core::mp4::{sample_from_nals, Mp4Muxer};
use ivms_core::ps::{Demuxer, Frame};
use ivms_core::recordings::{day_span, next_date, Clip, NvrTime};
use ivms_core::{rtsp_client, IvmsError, IsapiClient};
use std::io::{self, Read};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Máximo que se deja guardar de una vez (igual que la reproducción).
pub const MAX_SECS: u32 = 12 * 3600;

/// Descargas simultáneas: cada una ocupa una sesión de reproducción del NVR.
pub const MAX_PARALLEL: usize = 2;

/// Reloj de 90 kHz de PES y RTP.
const CLOCK: f64 = 90_000.0;

/// Descarga preparada: ya se comprobó que hay grabación en el intervalo.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Segundos desde la medianoche del NVR.
    pub start: u32,
    pub end: u32,
    pub clips: Vec<Clip>,
    pub filename: String,
    /// Cuándo se preparó: el vale caduca a los [`super::EXPORT_TTL`].
    pub created: Instant,
}

/// Resultado de preparar una descarga.
pub fn plan(
    client: &IsapiClient,
    track: u32,
    channel: &str,
    date: &str,
    start: u32,
    end: u32,
) -> Result<Plan, String> {
    if start >= end {
        return Err("la hora final debe ser posterior a la inicial".into());
    }
    if end - start > MAX_SECS {
        return Err(format!(
            "como máximo se pueden guardar {} horas de una vez",
            MAX_SECS / 3600
        ));
    }
    let (span_start, span_end) =
        day_span(date).ok_or_else(|| "fecha no válida (YYYY-MM-DD)".to_string())?;

    let all = client
        .search_recordings(track, &span_start, &span_end)
        .map_err(|e| format!("no se pudo buscar grabaciones: {e}"))?;

    let clips: Vec<Clip> = all
        .into_iter()
        .filter(|c| c.end_sec > start && c.start_sec < end && c.playback_uri.is_some())
        .collect();

    if clips.is_empty() {
        return Err("no hay grabación en ese intervalo".into());
    }

    Ok(Plan {
        start,
        end,
        filename: filename(channel, date, start, end),
        clips,
        created: Instant::now(),
    })
}

/// `CH1_20261214_030000-031500.mp4`
pub fn filename(channel: &str, date: &str, start: u32, end: u32) -> String {
    let day = date.replace('-', "");
    format!(
        "CH{channel}_{day}_{}-{}.mp4",
        compact(start),
        compact(end.min(86_400))
    )
}

fn compact(secs: u32) -> String {
    format!(
        "{:02}{:02}{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Flujo MP4 listo para mandar al navegador.
pub struct ExportReader {
    rx: Receiver<Result<Vec<u8>, String>>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
    /// Contador de descargas activas que se libera al soltar el flujo.
    active: Arc<AtomicUsize>,
}

impl Read for ExportReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.buf.len() {
                let n = (self.buf.len() - self.pos).min(out.len());
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                if self.pos == self.buf.len() {
                    self.buf.clear();
                    self.pos = 0;
                }
                return Ok(n);
            }
            if self.done {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(Ok(chunk)) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Ok(Err(e)) => {
                    self.done = true;
                    return Err(io::Error::other(e));
                }
                Err(_) => {
                    self.done = true;
                    return Ok(0);
                }
            }
        }
    }
}

impl Drop for ExportReader {
    fn drop(&mut self) {
        // Suelta el hueco aunque el navegador corte la descarga a medias.
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Arranca la descarga y espera al primer bloque (o al error), para que la
/// respuesta HTTP pueda ser un JSON de error en vez de un MP4 roto.
///
/// `active` cuenta las descargas en curso: el NVR reparte su disco y su red
/// entre todas, así que no se dejan lanzar más de [`MAX_PARALLEL`].
pub fn start(
    client: Arc<IsapiClient>,
    plan: Plan,
    active: Arc<AtomicUsize>,
) -> Result<ExportReader, String> {
    if active.fetch_add(1, Ordering::SeqCst) >= MAX_PARALLEL {
        active.fetch_sub(1, Ordering::SeqCst);
        return Err("ya hay varias descargas en curso; espera a que terminen".into());
    }

    let (tx, rx) = sync_channel::<Result<Vec<u8>, String>>(4);

    thread::spawn(move || {
        if let Err(e) = run(&tx, &client, &plan) {
            let _ = tx.send(Err(e));
        }
    });

    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(Ok(chunk)) => Ok(ExportReader {
            rx,
            buf: chunk,
            pos: 0,
            done: false,
            active,
        }),
        Ok(Err(e)) => {
            active.fetch_sub(1, Ordering::SeqCst);
            Err(e)
        }
        Err(_) => {
            active.fetch_sub(1, Ordering::SeqCst);
            Err("el equipo tardó demasiado en empezar a enviar".into())
        }
    }
}

/// Estado del recorte mientras se leen fotogramas.
struct Recorder {
    start: f64,
    end: f64,
    mux: Mp4Muxer,
    started: bool,
    /// SPS/PPS vistos en cualquier fotograma anterior al inicio.
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    init_sent: bool,
    /// Fotograma pendiente: su duración se conoce al llegar el siguiente.
    pending: Option<(Vec<u8>, bool)>,
    prev_t: Option<f64>,
    typical: u32,
}

impl Recorder {
    fn new(start: u32, end: u32) -> Self {
        Self {
            start: start as f64,
            end: end as f64,
            mux: Mp4Muxer::new(),
            started: false,
            sps: None,
            pps: None,
            init_sent: false,
            pending: None,
            prev_t: None,
            typical: 3600,
        }
    }

    /// Procesa un fotograma; devuelve los bytes a enviar y si ya se pasó del
    /// final (para cortar la descarga del clip).
    fn push(&mut self, frame: &Frame, t: f64) -> Result<(Vec<u8>, bool), String> {
        let mut out = Vec::new();

        if let Some(sps) = frame.nal(7) {
            self.sps = Some(sps.to_vec());
        }
        if let Some(pps) = frame.nal(8) {
            self.pps = Some(pps.to_vec());
        }

        // La cabecera se manda en cuanto hay SPS/PPS, aunque el intervalo
        // pedido esté más adelante: el navegador empieza a descargar ya.
        if !self.init_sent {
            if let (Some(sps), Some(pps)) = (&self.sps, &self.pps) {
                out.extend_from_slice(&Mp4Muxer::init_segment(sps, pps)?);
                self.init_sent = true;
            }
        }

        if !self.started {
            if !frame.keyframe || t + 0.001 < self.start || !self.init_sent {
                return Ok((out, false));
            }
            self.started = true;
        }

        if t >= self.end {
            return Ok((out, true));
        }

        let sample = sample_from_nals(&frame.nals);
        if sample.is_empty() {
            return Ok((out, false));
        }

        if let Some((prev_sample, prev_key)) = self.pending.take() {
            let duration = match self.prev_t {
                Some(p) => ticks(t - p, self.typical),
                None => self.typical,
            };
            if duration <= 18_000 {
                self.typical = duration;
            }
            out.extend_from_slice(&self.mux.fragment(&prev_sample, duration, prev_key));
        }

        self.pending = Some((sample, frame.keyframe));
        self.prev_t = Some(t);
        Ok((out, false))
    }

    /// Cierra el último fotograma pendiente.
    fn finish(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some((sample, key)) = self.pending.take() {
            out.extend_from_slice(&self.mux.fragment(&sample, self.typical, key));
        }
        out
    }
}

/// Diferencia de PTS teniendo en cuenta que el contador da la vuelta.
fn delta(prev: u64, cur: u64) -> u64 {
    const MOD: u64 = 1 << 33;
    let d = cur.wrapping_sub(prev) & (MOD - 1);
    if d > MOD / 2 {
        0
    } else {
        d
    }
}

fn ticks(secs: f64, typical: u32) -> u32 {
    let v = (secs * CLOCK).round();
    if v <= 0.0 || v > 90_000.0 * 30.0 {
        return typical.max(1);
    }
    v as u32
}

fn download_error(detail: String) -> IvmsError {
    IvmsError::Parse {
        path: "/ISAPI/ContentMgmt/download".into(),
        detail,
    }
}

/// Guarda el intervalo pedido. Primero por RTSP (búsqueda real y `Scale: 8`);
/// si el equipo no tiene RTSP disponible se cae al `ContentMgmt/download`.
fn run(
    tx: &SyncSender<Result<Vec<u8>, String>>,
    client: &IsapiClient,
    plan: &Plan,
) -> Result<(), String> {
    let mut rec = Recorder::new(plan.start, plan.end);

    match run_rtsp(tx, client, plan, &mut rec) {
        Ok(sent) => finish(tx, &mut rec, sent),
        Err(e) if !rec.init_sent => {
            crate::log_line(&format!(
                "[export] RTSP no disponible ({e}); se usa la descarga HTTP"
            ));
            let mut rec = Recorder::new(plan.start, plan.end);
            let sent = run_ps(tx, client, plan, &mut rec)?;
            finish(tx, &mut rec, sent)
        }
        Err(e) => Err(e),
    }
}

fn finish(
    tx: &SyncSender<Result<Vec<u8>, String>>,
    rec: &mut Recorder,
    sent_any: bool,
) -> Result<(), String> {
    if !rec.started {
        return Err("no hay imagen en ese intervalo".into());
    }
    let tail = rec.finish();
    if !tail.is_empty() {
        let _ = tx.send(Ok(tail));
        return Ok(());
    }
    if !sent_any {
        return Err("no se pudo generar el vídeo".into());
    }
    Ok(())
}

/// Horas compactas del equipo para un segundo del día (admite medianoche).
fn compact_at(base: NvrTime, secs: u32) -> String {
    if let Some(t) = base.at_seconds(secs) {
        return t.compact();
    }
    let (year, month, day) = next_date(base.year, base.month, base.day);
    NvrTime {
        year,
        month,
        day,
        hour: 0,
        minute: 0,
        second: 0,
    }
    .compact()
}

/// Reproduce el intervalo por RTSP a 8× y lo va empaquetando en MP4.
///
/// Devuelve si se llegó al final del intervalo pedido.
fn run_rtsp(
    tx: &SyncSender<Result<Vec<u8>, String>>,
    client: &IsapiClient,
    plan: &Plan,
    rec: &mut Recorder,
) -> Result<bool, String> {
    let (host, username, password) = client.rtsp_credentials();
    let mut sent_any = false;

    for clip in &plan.clips {
        let from = clip.start_sec.max(plan.start);
        let to = clip.end_sec.min(plan.end);
        if from >= to {
            continue;
        }
        let uri = clip
            .playback_uri
            .as_deref()
            .ok_or_else(|| "el equipo no publicó la URL de la grabación".to_string())?;
        let base = rtsp_client::stream_path(uri)
            .ok_or_else(|| "URL de grabación no válida".to_string())?;
        let date = NvrTime::parse(&clip.start)
            .ok_or_else(|| "fecha de la grabación no válida".to_string())?;

        // El equipo corta las sesiones RTSP largas a los ~200 s de contenido;
        // se piden tramos de 180 s y se enlazan en el mismo MP4.
        const CHUNK_SECS: u32 = 180;
        let mut seg_from = from;
        while seg_from < to {
            let seg_to = to.min(seg_from + CHUNK_SECS);
            let path = format!(
                "{base}?starttime={}&endtime={}",
                compact_at(date, seg_from),
                compact_at(date, seg_to)
            );

            let mut opts = rtsp_client::Options::new(
                &host,
                ivms_core::DEFAULT_RTSP_PORT,
                &username,
                &password,
                &path,
            );
            opts.speed = 8;

            let anchor = seg_from as f64;
            let mut failure: Option<String> = None;
            let mut done = false;
            let _stats = rtsp_client::play(&opts, |frame| {
                let t = anchor + frame.pts as f64 / CLOCK;
                if t >= seg_to as f64 {
                    done = true;
                    return false;
                }
                let (bytes, stop) = match rec.push(frame, t) {
                    Ok(v) => v,
                    Err(e) => {
                        failure = Some(e);
                        return false;
                    }
                };
                if !bytes.is_empty() {
                    sent_any = true;
                    if tx.send(Ok(bytes)).is_err() {
                        failure = Some("el navegador canceló la descarga".into());
                        return false;
                    }
                }
                if stop {
                    done = true;
                    return false;
                }
                true
            })
            .map_err(|e| {
                let detail = format!("no se pudo reproducir la grabación: {e}");
                crate::log_line(&format!(
                    "[export] rtsp {seg_from}..{seg_to} falló: {detail}"
                ));
                detail
            })?;

            if let Some(e) = failure {
                return Err(e);
            }
            seg_from = seg_to;
            if done && seg_to >= plan.end {
                break;
            }
        }
    }

    Ok(sent_any)
}

/// Camino de emergencia: descarga HTTP en MPEG-PS, demultiplexa y recorta.
fn run_ps(
    tx: &SyncSender<Result<Vec<u8>, String>>,
    client: &IsapiClient,
    plan: &Plan,
    rec: &mut Recorder,
) -> Result<bool, String> {
    let mut sent_any = false;

    for clip in &plan.clips {
        let Some(uri) = clip.playback_uri.as_deref() else {
            continue;
        };
        let base = clip.start_sec as f64;
        let mut demux = Demuxer::new();
        let mut frames: Vec<Frame> = Vec::new();
        let mut last_pts: Option<u64> = None;
        let mut elapsed: u64 = 0;
        let mut cut = false;

        let _got = client
            .download(uri, |chunk| {
                demux.push(chunk, &mut frames);
                for frame in frames.drain(..) {
                    if let Some(prev) = last_pts {
                        elapsed += delta(prev, frame.pts);
                    }
                    last_pts = Some(frame.pts);
                    let t = base + elapsed as f64 / CLOCK;

                    let (bytes, stop) = rec.push(&frame, t).map_err(download_error)?;
                    if !bytes.is_empty() {
                        sent_any = true;
                        tx.send(Ok(bytes))
                            .map_err(|_| download_error("el navegador canceló la descarga".into()))?;
                    }
                    if stop {
                        cut = true;
                        break;
                    }
                }
                Ok(!cut)
            })
            .map_err(|e| format!("no se pudo descargar la grabación: {e}"))?;

        if cut {
            break;
        }
    }

    Ok(sent_any)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivms_core::ps::Frame;

    fn frame(pts: u64, key: bool) -> Frame {
        let mut nals = vec![vec![0x09, 0x10]];
        if key {
            nals.push(vec![
                0x67, 0x64, 0x00, 0x1f, 0xad, 0x84, 0x01, 0x0c, 0x20, 0x08, 0x61, 0x00, 0x43,
                0x08, 0x02, 0x18, 0x40, 0x10, 0xc2, 0x00, 0x84, 0x3b, 0x50, 0x28, 0x02, 0xdd,
                0x08, 0x00, 0x00, 0x38, 0x40, 0x00, 0x0a, 0xfc, 0x84, 0x20,
            ]);
            nals.push(vec![0x68, 0xee, 0x3c, 0xb0]);
            nals.push(vec![0x65, 0xaa]);
        } else {
            nals.push(vec![0x41, 0xbb]);
        }
        Frame {
            pts,
            keyframe: key,
            nals,
        }
    }

    #[test]
    fn cuts_from_keyframe_and_skips_previous() {
        let mut r = Recorder::new(10, 11);
        // Antes del intervalo: solo se manda la cabecera.
        let (init, _) = r.push(&frame(0, true), 0.0).unwrap();
        assert_eq!(&init[4..8], b"ftyp");
        // 10 s: IDR del inicio del intervalo.
        let (bytes, stop) = r.push(&frame(900_000, true), 10.0).unwrap();
        assert!(!stop);
        assert!(bytes.is_empty());
        // 10,04 s: llega el siguiente; se emite el primero.
        let (frag, _) = r.push(&frame(903_600, false), 10.04).unwrap();
        assert_eq!(&frag[4..8], b"moof");
        // 11 s: se pasa del final.
        let (_, stop) = r.push(&frame(990_000, false), 11.0).unwrap();
        assert!(stop);
        assert!(!r.finish().is_empty());
    }

    #[test]
    fn waits_for_a_keyframe_inside_the_range() {
        let mut r = Recorder::new(5, 6);
        // Un IDR anterior al intervalo da el SPS/PPS y la cabecera MP4.
        let (init, stop) = r.push(&frame(360_000, true), 4.0).unwrap();
        assert!(!stop);
        assert_eq!(&init[4..8], b"ftyp");
        // P dentro del intervalo, todavía sin IDR: no se emite nada.
        let (bytes, stop) = r.push(&frame(450_000, false), 5.0).unwrap();
        assert!(!stop);
        assert!(bytes.is_empty());
        // El primer IDR del intervalo arranca el vídeo.
        let (_, stop) = r.push(&frame(452_000, true), 5.5).unwrap();
        assert!(!stop);
        let (frag, _) = r.push(&frame(454_000, false), 5.52).unwrap();
        assert_eq!(&frag[4..8], b"moof");
    }

    #[test]
    fn pts_wraps_are_handled() {
        assert_eq!(delta(10, 20), 10);
        assert_eq!(delta((1u64 << 33) - 10, 20), 30);
        assert_eq!(delta(20, 10), 0);
    }

    #[test]
    fn builds_file_names() {
        assert_eq!(
            filename("1", "2026-12-14", 3 * 3600, 3 * 3600 + 900),
            "CH1_20261214_030000-031500.mp4"
        );
        assert_eq!(filename("10", "2026-12-14", 0, 86_400), "CH10_20261214_000000-240000.mp4");
    }
}
