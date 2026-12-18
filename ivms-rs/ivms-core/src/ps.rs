//! Demultiplexado del MPEG-PS que devuelve `/ISAPI/ContentMgmt/download`.
//!
//! El equipo no entrega un MP4 al descargar: entrega un flujo **MPEG-PS**
//! (cabecera propia `IMKH` + *packs* `00 00 01 BA` + PES `E0`) con H.264 en
//! *Annex B*. Este módulo separa los NAL de vídeo y los agrupa en fotogramas
//! usando las unidades de acceso (NAL 9), que el equipo inserta antes de cada
//! fotograma (verificado en un DVR Hikvision).
//!
//! El audio (`BD`, `C0`…) se descarta: el panel no reproduce sonido.

/// Un fotograma de vídeo ya completo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Marca de tiempo del PES, en unidades de 90 kHz (33 bits, puede dar la
    /// vuelta). El consumidor decide cómo convertirla a tiempo absoluto.
    pub pts: u64,
    /// Contiene un IDR (NAL 5): se puede empezar a decodificar aquí.
    pub keyframe: bool,
    /// NAL completos, sin códigos de inicio (`00 00 01`).
    pub nals: Vec<Vec<u8>>,
}

impl Frame {
    /// NAL de un tipo concreto (`7` = SPS, `8` = PPS, `5` = IDR…).
    pub fn nal(&self, kind: u8) -> Option<&[u8]> {
        self.nals
            .iter()
            .find(|n| n.first().map(|b| b & 0x1f) == Some(kind))
            .map(Vec::as_slice)
    }
}

/// Estado del ensamblado de NAL y fotogramas.
#[derive(Default)]
struct Assembler {
    /// Bytes del NAL actual (sin su código de inicio).
    bytes: Vec<u8>,
    /// Primer byte sin escanear de [`bytes`].
    scan: usize,
    /// NAL del fotograma en construcción.
    nals: Vec<Vec<u8>>,
    /// PTS del fotograma en construcción.
    pts: Option<u64>,
    /// Último PTS visto en un PES (se aplica al siguiente fotograma).
    pending: Option<u64>,
}

impl Assembler {
    fn reset(&mut self) {
        self.bytes.clear();
        self.scan = 0;
        self.nals.clear();
        self.pts = None;
        self.pending = None;
    }

    fn close(&mut self, out: &mut Vec<Frame>) {
        if self.nals.is_empty() {
            return;
        }
        let keyframe = self.nals.iter().any(|n| n[0] & 0x1f == 5);
        out.push(Frame {
            pts: self.pts.unwrap_or(0),
            keyframe,
            nals: std::mem::take(&mut self.nals),
        });
        self.pts = None;
    }

    /// Añade un NAL completo al fotograma en curso.
    fn nal(&mut self, nal: Vec<u8>, out: &mut Vec<Frame>) {
        match nal[0] & 0x1f {
            // Unidad de acceso: siempre abre un fotograma nuevo.
            9 => {
                self.close(out);
                self.pts = self.pending;
                self.nals.push(nal);
            }
            _ => {
                if self.nals.is_empty() {
                    self.pts = self.pending;
                }
                self.nals.push(nal);
            }
        }
    }

    /// Consume un trozo de PES: separa NAL y cierra fotogramas al ver una AUD.
    fn feed(&mut self, payload: &[u8], pts: Option<u64>, out: &mut Vec<Frame>) {
        if pts.is_some() {
            self.pending = pts;
        }
        self.bytes.extend_from_slice(payload);

        loop {
            match find_start_code(&self.bytes[self.scan.min(self.bytes.len())..]) {
                Some((at, len)) => {
                    let sc = self.scan.min(self.bytes.len()) + at;
                    let nal = self.bytes[..sc].to_vec();
                    self.bytes.drain(..sc + len);
                    self.scan = 0;
                    if !nal.is_empty() {
                        self.nal(nal, out);
                    }
                }
                None => {
                    // Los últimos bytes pueden ser el inicio de un código
                    // partido entre dos PES: se reescanearán al llegar más.
                    self.scan = self.bytes.len().saturating_sub(3);
                    break;
                }
            }
        }
    }

    fn finish(&mut self, out: &mut Vec<Frame>) {
        if !self.bytes.is_empty() {
            let nal = std::mem::take(&mut self.bytes);
            self.nal(nal, out);
        }
        self.close(out);
    }
}

/// Demultiplexor incremental: se le van dando los bytes de la descarga.
pub struct Demuxer {
    buf: Vec<u8>,
    /// Ya se consumió la cabecera `IMKH` y estamos en el primer *pack*.
    synced: bool,
    state: Assembler,
    /// Bytes de audio descartados (solo informativo).
    pub skipped: u64,
}

impl Default for Demuxer {
    fn default() -> Self {
        Self::new()
    }
}

impl Demuxer {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            synced: false,
            state: Assembler::default(),
            skipped: 0,
        }
    }

    /// Vacía el estado (una descarga nueva) sin perder la configuración.
    pub fn reset(&mut self) {
        self.buf.clear();
        self.synced = false;
        self.state.reset();
        self.skipped = 0;
    }

    /// Procesa un trozo y añade a `out` los fotogramas completos.
    pub fn push(&mut self, data: &[u8], out: &mut Vec<Frame>) {
        self.buf.extend_from_slice(data);
        self.parse(out);
    }

    /// Cierra el último fotograma (fin del flujo).
    pub fn finish(&mut self, out: &mut Vec<Frame>) {
        self.parse(out);
        self.state.finish(out);
    }

    fn parse(&mut self, out: &mut Vec<Frame>) {
        if !self.synced {
            // La cabecera IMKH (40 bytes) no es MPEG-PS: se tira hasta el
            // primer *pack*.
            match find_marker(&self.buf, 0xBA) {
                Some(at) => {
                    self.buf.drain(..at);
                    self.synced = true;
                }
                None => {
                    // Conserva los últimos bytes por si el marcador está partido.
                    let keep = self.buf.len().saturating_sub(3);
                    self.buf.drain(..keep);
                    return;
                }
            }
        }

        let Self { buf, state, .. } = self;
        let mut pos = 0usize;

        while pos + 4 <= buf.len() {
            if buf[pos..pos + 3] != [0, 0, 1] {
                // Desincronizado: busca el siguiente *pack*.
                match find_marker(&buf[pos + 1..], 0xBA) {
                    Some(at) => {
                        pos += 1 + at;
                        continue;
                    }
                    None => break,
                }
            }

            let sid = buf[pos + 3];
            if sid == 0xBA {
                if pos + 14 > buf.len() {
                    break;
                }
                // *Pack* MPEG-2: 14 bytes + relleno (`ff`). MPEG-1: 12 bytes.
                let pack = if buf[pos + 4] & 0xc0 == 0x40 {
                    14 + (buf[pos + 13] & 0x07) as usize
                } else {
                    12
                };
                if pos + pack > buf.len() {
                    break;
                }
                pos += pack;
                continue;
            }
            if sid == 0xB9 {
                pos += 4;
                continue;
            }
            if pos + 6 > buf.len() {
                break;
            }
            let len = u16::from_be_bytes([buf[pos + 4], buf[pos + 5]]) as usize;
            let total = 6 + len;
            if pos + total > buf.len() {
                break;
            }

            if (0xe0..=0xef).contains(&sid) {
                // PES de vídeo.
                let body = &buf[pos + 6..pos + total];
                if let Some((pts, start)) = pes_header(body) {
                    state.feed(&body[start..], pts, out);
                }
            } else if sid == 0xbd || (0xc0..=0xdf).contains(&sid) {
                self.skipped += total as u64;
            }
            pos += total;
        }

        buf.drain(..pos);
    }
}

/// Decodifica la cabecera de un PES MPEG-2 y devuelve `(pts, inicio del payload)`.
fn pes_header(body: &[u8]) -> Option<(Option<u64>, usize)> {
    if body.len() < 3 {
        return None;
    }
    if body[0] & 0xc0 != 0x80 {
        // MPEG-1: relleno `ff` y, si hay, cabecera con PTS.
        let mut i = 0;
        while i < body.len() && body[i] == 0xff {
            i += 1;
        }
        if i + 1 < body.len() && body[i] & 0xc0 == 0x40 {
            return Some((pts_of(&body[i + 1..]), i + 1 + 5));
        }
        return Some((None, i));
    }

    let flags = body[1];
    let header_len = body[2] as usize;
    let start = 3 + header_len;
    if start > body.len() {
        return None;
    }
    let pts = if flags & 0x80 != 0 {
        pts_of(&body[3..])
    } else {
        None
    };
    Some((pts, start))
}

/// PTS de 33 bits codificado en 5 bytes (marcadores incluidos).
fn pts_of(b: &[u8]) -> Option<u64> {
    if b.len() < 5 {
        return None;
    }
    Some(
        (((b[0] as u64) >> 1) & 0x07) << 30
            | (b[1] as u64) << 22
            | ((b[2] as u64) >> 1) << 15
            | (b[3] as u64) << 7
            | ((b[4] as u64) >> 1),
    )
}

/// Posición (relativa) de un código de inicio `00 00 01 <id>`.
fn find_marker(buf: &[u8], id: u8) -> Option<usize> {
    (0..buf.len().saturating_sub(3))
        .find(|&i| buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 && buf[i + 3] == id)
}

/// Busca un código de inicio de NAL y devuelve `(posición, longitud)`.
///
/// Los códigos de 4 bytes (`00 00 00 01`) se reconocen porque el byte anterior
/// es un cero; así el NAL no arrastra ceros de relleno.
fn find_start_code(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 3 <= buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 {
            if i > 0 && buf[i - 1] == 0 {
                return Some((i - 1, 4));
            }
            return Some((i, 3));
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// *Pack* MPEG-2 con 6 bytes de relleno (como el del equipo).
    fn pack() -> Vec<u8> {
        let mut v = vec![0, 0, 1, 0xba, 0x5f, 0xf9, 0xcd, 0x9c, 0xd4, 0x01, 0x02, 0x8f, 0x63, 0xfe];
        v.extend_from_slice(&[0xff, 0xff, 0x00, 0x7f, 0x63, 0x3a]);
        v
    }

    fn pes(pts: Option<u64>, payload: &[u8]) -> Vec<u8> {
        let mut header = vec![0x8c, if pts.is_some() { 0x80 } else { 0x00 }];
        if let Some(p) = pts {
            header.push(0x05);
            header.push(0x21 | (((p >> 30) & 0x07) as u8) << 1);
            header.push((p >> 22) as u8);
            header.push((((p >> 15) & 0x7f) as u8) << 1 | 0x01);
            header.push((p >> 7) as u8);
            header.push(((p & 0x7f) as u8) << 1 | 0x01);
        } else {
            header.push(0x00);
        }
        let mut v = Vec::new();
        v.extend_from_slice(&[0, 0, 1, 0xe0]);
        v.extend_from_slice(&((header.len() + payload.len()) as u16).to_be_bytes());
        v.extend_from_slice(&header);
        v.extend_from_slice(payload);
        v
    }

    fn nal(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 1, kind];
        v.extend_from_slice(data);
        v
    }

    fn stream(frames: &[(u64, bool)]) -> Vec<u8> {
        let mut v = b"IMKH\x02\x01\x00\x00\x02\x00\x00\x01\x10\x71\x01\x10\x40\x1f".to_vec();
        v.extend_from_slice(&[0u8; 24]);
        for (pts, idr) in frames {
            v.extend_from_slice(&pack());
            let mut payload = nal(9, &[0x10]);
            payload.extend_from_slice(&nal(7, &[0x64, 0x00, 0x1f]));
            payload.extend_from_slice(&nal(8, &[0xee, 0x3c]));
            payload.extend_from_slice(&nal(if *idr { 5 } else { 1 }, &[0xb8, 0x00]));
            v.extend_from_slice(&pes(Some(*pts), &payload));
        }
        v
    }

    #[test]
    fn splits_frames_and_reads_pts() {
        let mut d = Demuxer::new();
        let mut out = Vec::new();
        d.push(&stream(&[(90_000, true), (93_600, false)]), &mut out);
        d.finish(&mut out);

        assert_eq!(out.len(), 2);
        assert_eq!(out[0].pts, 90_000);
        assert!(out[0].keyframe);
        assert_eq!(out[0].nals.len(), 4);
        assert_eq!(out[0].nal(7), Some(&[7u8, 0x64, 0x00, 0x1f][..]));
        assert_eq!(out[1].pts, 93_600);
        assert!(!out[1].keyframe);
    }

    /// Un PES sin PTS continúa el fotograma anterior; la AUD abre el siguiente.
    #[test]
    fn joins_pes_of_the_same_frame() {
        let mut d = Demuxer::new();
        let mut out = Vec::new();
        let mut v = b"IMKH\x02\x01\x00\x00\x02\x00\x00\x01\x10\x71\x01\x10\x40\x1f".to_vec();
        v.extend_from_slice(&[0u8; 24]);
        v.extend_from_slice(&pack());
        v.extend_from_slice(&pes(Some(900), &nal(9, &[0x10])));
        v.extend_from_slice(&pes(Some(900), &nal(7, &[0x64])));
        v.extend_from_slice(&pes(None, &nal(5, &[1, 2, 3])));
        v.extend_from_slice(&pack());
        v.extend_from_slice(&pes(Some(4500), &nal(9, &[0x10])));
        v.extend_from_slice(&pes(None, &nal(1, &[4, 5, 6])));
        d.push(&v, &mut out);
        d.finish(&mut out);

        assert_eq!(out.len(), 2);
        assert_eq!(out[0].nals.len(), 3);
        assert!(out[0].keyframe);
        assert_eq!(out[1].pts, 4500);
        assert_eq!(out[1].nals[1], vec![0x01, 4, 5, 6]);
    }

    #[test]
    fn handles_split_nals_and_start_codes() {
        let mut d = Demuxer::new();
        let mut out = Vec::new();
        let mut v = b"IMKH\x02\x01\x00\x00\x02\x00\x00\x01\x10\x71\x01\x10\x40\x1f".to_vec();
        v.extend_from_slice(&[0u8; 24]);
        v.extend_from_slice(&pack());
        // Fotograma partido en dos PES: el código de inicio de la AUD se
        // trocea entre ambos.
        v.extend_from_slice(&pes(Some(1), &[0, 0]));
        v.extend_from_slice(&pes(None, &[1, 9, 0x10, 0, 0, 1, 5, 0xaa]));
        d.push(&v[..v.len() - 2], &mut out);
        d.push(&v[v.len() - 2..], &mut out);
        d.finish(&mut out);

        assert_eq!(out.len(), 1);
        assert!(out[0].keyframe);
        assert_eq!(out[0].nals[0], vec![0x09, 0x10]);
        assert_eq!(out[0].nals[1], vec![0x05, 0xaa]);
    }

    #[test]
    fn ignores_audio_but_counts_it() {
        let mut d = Demuxer::new();
        let mut out = Vec::new();
        let mut v = b"IMKH\x02\x01\x00\x00\x02\x00\x00\x01\x10\x71\x01\x10\x40\x1f".to_vec();
        v.extend_from_slice(&[0u8; 24]);
        v.extend_from_slice(&pack());
        let mut audio = vec![0, 0, 1, 0xbd];
        audio.extend_from_slice(&(4u16).to_be_bytes());
        audio.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        v.extend_from_slice(&audio);
        v.extend_from_slice(&pes(Some(100), &nal(9, &[0x10])));
        d.push(&v, &mut out);
        d.finish(&mut out);

        assert!(d.skipped >= 10);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn decodes_pes_pts() {
        let p = 4_288_459_674u64 & ((1u64 << 33) - 1);
        let body = &pes(Some(p), &[])[6..];
        let (pts, _) = pes_header(body).unwrap();
        assert_eq!(pts, Some(p));
    }
}
