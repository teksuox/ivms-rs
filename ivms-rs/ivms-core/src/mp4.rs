//! Empaquetado de H.264 en **MP4 fragmentado** para descargar grabaciones.
//!
//! `ivms-web` no puede guardar el MPEG-PS tal cual: ningún navegador lo
//! reproduce. Aquí se convierte a fMP4 (`ftyp` + `moov` + fragmentos
//! `moof`/`mdat`), el mismo formato que usa el MSE del panel y que go2rtc
//! publica en `/api/stream.mp4`.
//!
//! Se escribe un fragmento por fotograma: no hace falta `Seek` ni conocer el
//! tamaño final, así que la descarga empieza a llegar al navegador en cuanto
//! aparece el primer fotograma clave.

/// Primeros campos del SPS que necesita el contenedor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpsInfo {
    pub profile: u8,
    pub compat: u8,
    pub level: u8,
    pub width: u16,
    pub height: u16,
}

/// Lector de bits con Golomb exponencial (para el SPS).
struct BitReader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl BitReader<'_> {
    fn bit(&mut self) -> Option<u32> {
        if self.bit / 8 >= self.data.len() {
            return None;
        }
        let byte = self.data[self.bit / 8];
        let value = (byte >> (7 - self.bit % 8)) & 1;
        self.bit += 1;
        Some(value as u32)
    }

    fn bits(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Some(v)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.bit = self.bit.checked_add(n)?;
        (self.bit / 8 <= self.data.len()).then_some(())
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = if zeros == 0 { 0 } else { self.bits(zeros)? };
        Some((1u32 << zeros) - 1 + rest)
    }

    fn se(&mut self) -> Option<i32> {
        let v = self.ue()? as i64;
        Some(if v % 2 == 0 { -(v / 2) as i32 } else { (v / 2 + 1) as i32 })
    }
}

/// Lee perfil, nivel y tamaño visible del SPS (sin las extensiones opcionales
/// de alta precisión, que no cambian el tamaño de la imagen).
pub fn parse_sps(sps: &[u8]) -> Option<SpsInfo> {
    if sps.len() < 4 || sps[0] & 0x1f != 7 {
        return None;
    }
    let mut r = BitReader {
        data: &sps[1..],
        bit: 0,
    };
    let profile = r.bits(8)? as u8;
    let compat = r.bits(8)? as u8;
    let level = r.bits(8)? as u8;

    r.ue()?; // seq_parameter_set_id
    let chroma;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma = r.ue()?;
        if chroma == 3 {
            r.skip(1)?;
        }
        r.ue()?; // bit_depth_luma_minus8
        r.ue()?; // bit_depth_chroma_minus8
        r.skip(1)?; // qpprime_y_zero_transform_bypass_flag
        if r.bit()? == 1 {
            let lists = if chroma != 3 { 8 } else { 12 };
            for i in 0..lists {
                if r.bit()? == 1 {
                    let size = if i < 6 { 16 } else { 64 };
                    let mut last = 8i32;
                    let mut next = 8i32;
                    for _ in 0..size {
                        if next != 0 {
                            next = (last + r.se()? + 256) % 256;
                        }
                        last = if next == 0 { last } else { next };
                    }
                }
            }
        }
    }

    r.ue()?; // log2_max_frame_num_minus4
    let poc = r.ue()?;
    if poc == 0 {
        r.ue()?;
    } else if poc == 1 {
        r.skip(1)?;
        r.se()?;
        r.se()?;
        for _ in 0..r.ue()? {
            r.se()?;
        }
    }
    r.ue()?; // max_num_ref_frames
    r.skip(1)?; // gaps_in_frame_num_value_allowed_flag

    let width_mbs = r.ue()? + 1;
    let height_map = r.ue()? + 1;
    let frame_mbs_only = r.bit()?;
    if frame_mbs_only == 0 {
        r.skip(1)?;
    }
    r.skip(1)?; // direct_8x8_inference_flag

    let (mut left, mut right, mut top, mut bottom) = (0, 0, 0, 0);
    if r.bit()? == 1 {
        left = r.ue()?;
        right = r.ue()?;
        top = r.ue()?;
        bottom = r.ue()?;
    }

    let width = width_mbs * 16 - 2 * (left + right);
    let height = (2 - frame_mbs_only) * height_map * 16 - 2 * (top + bottom);

    Some(SpsInfo {
        profile,
        compat,
        level,
        width: u16::try_from(width).ok()?,
        height: u16::try_from(height).ok()?,
    })
}

/// Constructor de cajas ISO-BMFF con tamaños que se rellenan al cerrar.
#[derive(Default)]
struct Atoms {
    bytes: Vec<u8>,
    open: Vec<usize>,
}

impl Atoms {
    fn start(&mut self, name: &[u8; 4]) {
        self.open.push(self.bytes.len());
        self.bytes.extend_from_slice(&[0, 0, 0, 0]);
        self.bytes.extend_from_slice(name);
    }

    fn end(&mut self) {
        let at = self.open.pop().expect("caja abierta");
        let size = (self.bytes.len() - at) as u32;
        self.bytes[at..at + 4].copy_from_slice(&size.to_be_bytes());
    }

    fn u8(&mut self, v: u8) {
        self.bytes.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.bytes.extend_from_slice(&v.to_be_bytes());
    }

    fn u24(&mut self, v: u32) {
        self.bytes.extend_from_slice(&v.to_be_bytes()[1..]);
    }

    fn u32(&mut self, v: u32) {
        self.bytes.extend_from_slice(&v.to_be_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.bytes.extend_from_slice(&v.to_be_bytes());
    }

    fn skip(&mut self, n: usize) {
        self.bytes.extend(std::iter::repeat(0u8).take(n));
    }

    fn raw(&mut self, b: &[u8]) {
        self.bytes.extend_from_slice(b);
    }

    /// Matriz de transformación identidad (16.16 fijo).
    fn matrix(&mut self) {
        for v in [
            0x0001_0000u32,
            0,
            0,
            0,
            0x0001_0000,
            0,
            0,
            0,
            0x4000_0000,
        ] {
            self.u32(v);
        }
    }

    fn full(&mut self, name: &[u8; 4], version: u8, flags: u32) {
        self.start(name);
        self.u8(version);
        self.u24(flags);
    }
}

/// Flags de muestra: IDR o predicción.
const SAMPLE_IDR: u32 = 0x0200_0000;
const SAMPLE_P: u32 = 0x0101_0000;

impl Mp4Muxer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Segmento inicial (`ftyp` + `moov`) a partir del SPS/PPS del primer IDR.
    pub fn init_segment(sps: &[u8], pps: &[u8]) -> Result<Vec<u8>, String> {
        let info = parse_sps(sps).ok_or("el SPS del equipo no se puede interpretar")?;
        if sps.len() > 255 || pps.len() > 255 {
            return Err("SPS/PPS demasiado grandes".into());
        }

        let mut a = Atoms::default();

        // ftyp
        a.start(b"ftyp");
        a.raw(b"iso5");
        a.u32(512);
        a.raw(b"iso5");
        a.raw(b"iso6");
        a.raw(b"mp41");
        a.end();

        a.start(b"moov");

        // mvhd
        a.full(b"mvhd", 0, 0);
        a.u32(0); // creation
        a.u32(0); // modification
        a.u32(1000); // timescale
        a.u32(0); // duration (fragmentado)
        a.u32(0x0001_0000); // rate 1.0
        a.u16(0x0100); // volume 1.0
        a.skip(10);
        a.matrix();
        a.skip(24);
        a.u32(0xffff_ffff); // next track id
        a.end();

        a.start(b"trak");
        // tkhd
        a.full(b"tkhd", 0, 3); // habilitado y en la película
        a.u32(0);
        a.u32(0);
        a.u32(1); // track id
        a.u32(0);
        a.u32(0); // duration
        a.skip(8);
        a.u16(0); // layer
        a.u16(0); // alternate group
        a.u16(0); // volume (vídeo)
        a.u16(0);
        a.matrix();
        a.u32((info.width as u32) << 16);
        a.u32((info.height as u32) << 16);
        a.end();

        a.start(b"mdia");
        // mdhd
        a.full(b"mdhd", 0, 0);
        a.u32(0);
        a.u32(0);
        a.u32(90_000); // timescale: PTS del MPEG-PS
        a.u32(0);
        a.u16(0x55c4); // "und"
        a.u16(0);
        a.end();

        // hdlr
        a.full(b"hdlr", 0, 0);
        a.u32(0);
        a.raw(b"vide");
        a.skip(12);
        a.raw(b"VideoHandler\0");
        a.end();

        a.start(b"minf");
        // vmhd
        a.full(b"vmhd", 0, 1);
        a.u16(0);
        a.skip(6);
        a.end();

        a.start(b"dinf");
        a.full(b"dref", 0, 0);
        a.u32(1);
        a.full(b"url ", 0, 1); // auto-contenido
        a.end();
        a.end();
        a.end();

        a.start(b"stbl");
        a.full(b"stsd", 0, 0);
        a.u32(1);

        // avc1
        a.start(b"avc1");
        a.skip(6);
        a.u16(1); // data_reference_index
        a.skip(16);
        a.u16(info.width);
        a.u16(info.height);
        a.u32(0x0048_0000); // 72 ppp
        a.u32(0x0048_0000);
        a.u32(0);
        a.u16(1); // frame_count
        a.skip(32); // compressorname
        a.u16(24); // depth
        a.u16(0xffff);
        // avcC
        a.start(b"avcC");
        a.u8(1);
        a.u8(info.profile);
        a.u8(info.compat);
        a.u8(info.level);
        a.u8(0xff); // longitud de NAL de 4 bytes
        a.u8(0xe1);
        a.u8(sps.len() as u8);
        a.raw(sps);
        a.u8(1);
        a.u8(pps.len() as u8);
        a.raw(pps);
        a.end();
        // pasp
        a.start(b"pasp");
        a.u32(1);
        a.u32(1);
        a.end();
        a.end(); // avc1
        a.end(); // stsd

        for name in [b"stts", b"stsc", b"stsz", b"stco"] {
            a.full(name, 0, 0);
            a.u32(0);
            a.end();
        }
        a.end(); // stbl
        a.end(); // minf
        a.end(); // mdia
        a.end(); // trak

        a.start(b"mvex");
        a.full(b"trex", 0, 0);
        a.u32(1); // track id
        a.u32(1); // sample description index
        a.u32(0);
        a.u32(0);
        a.u32(0);
        a.end();
        a.end(); // mvex

        a.end(); // moov
        Ok(a.bytes)
    }

    /// Fragmento con un único fotograma ya en formato AVCC.
    pub fn fragment(&mut self, sample: &[u8], duration: u32, keyframe: bool) -> Vec<u8> {
        self.seq += 1;
        let duration = duration.max(1);
        let flags = if keyframe { SAMPLE_IDR } else { SAMPLE_P };

        let mut a = Atoms::default();
        a.start(b"moof");

        a.full(b"mfhd", 0, 0);
        a.u32(self.seq);
        a.end();

        a.start(b"traf");
        // tfhd: duración, tamaño y flags por defecto; base = inicio del moof
        a.full(b"tfhd", 0, 0x000008 | 0x000010 | 0x000020 | 0x020000);
        a.u32(1);
        a.u32(duration);
        a.u32(sample.len() as u32);
        a.u32(flags);
        a.end();

        a.full(b"tfdt", 1, 0);
        a.u64(self.dts);
        a.end();

        a.full(b"trun", 0, 0x000001 | 0x000100 | 0x000200 | 0x000400);
        a.u32(1); // muestras
        let offset_at = a.bytes.len();
        a.u32(0); // se rellena abajo
        a.u32(duration);
        a.u32(sample.len() as u32);
        a.u32(flags);
        a.end(); // trun
        a.end(); // traf
        a.end(); // moof

        // `data_offset` se mide desde el inicio del `moof`: su tamaño + la
        // cabecera del `mdat`.
        let data_offset = (a.bytes.len() + 8) as u32;
        a.bytes[offset_at..offset_at + 4].copy_from_slice(&data_offset.to_be_bytes());

        a.start(b"mdat");
        a.raw(sample);
        a.end();

        self.dts += duration as u64;
        a.bytes
    }

    /// Marca de tiempo acumulada que llevaba el muxer (diagnóstico y pruebas).
    pub fn dts(&self) -> u64 {
        self.dts
    }
}

/// Convierte NAL en *Annex B* a una muestra AVCC (longitudes de 4 bytes).
///
/// Se descartan las unidades de acceso: el contenedor ya marca los fotogramas.
pub fn sample_from_nals(nals: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nals.iter().map(|n| n.len() + 4).sum());
    for nal in nals {
        if nal.is_empty() || nal[0] & 0x1f == 9 {
            continue;
        }
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

/// Estado de escritura de una descarga MP4.
#[derive(Default)]
pub struct Mp4Muxer {
    seq: u32,
    dts: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    fn boxes(mut b: &[u8]) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        while b.len() >= 8 {
            let size = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
            let name = String::from_utf8_lossy(&b[4..8]).to_string();
            if size < 8 || size > b.len() {
                break;
            }
            out.push((name, size));
            b = &b[size..];
        }
        out
    }

    /// SPS real de un DVR Hikvision (1280x720, High 3.1).
    const SPS: &str = "6764001fad84010c20086100430802184010c200843b502802dd0800003840000afc8420";
    const PPS: &str = "68ee3cb0";

    #[test]
    fn reads_sps_size() {
        let info = parse_sps(&hex(SPS)).unwrap();
        assert_eq!(info.width, 1280);
        assert_eq!(info.height, 720);
        assert_eq!(info.profile, 100);
        assert_eq!(info.level, 31);
        assert!(parse_sps(&[0x67, 0x42]).is_none());
    }

    #[test]
    fn builds_init_segment() {
        let init = Mp4Muxer::init_segment(&hex(SPS), &hex(PPS)).unwrap();
        assert_eq!(&init[4..8], b"ftyp");
        assert_eq!(boxes(&init)[0].0, "ftyp");
        let top = boxes(&init);
        assert_eq!(top[1].0, "moov");
        assert!(init.windows(4).any(|w| w == b"avc1"));
        assert!(init.windows(4).any(|w| w == b"avcC"));
    }

    #[test]
    fn fragment_offsets_point_into_mdat() {
        let mut m = Mp4Muxer::new();
        let sample = vec![0u8; 100];
        let frag = m.fragment(&sample, 3600, true);

        let top = boxes(&frag);
        assert_eq!(top[0].0, "moof");
        assert_eq!(top[1].0, "mdat");
        assert_eq!(top[1].1, 108);
        assert_eq!(top[0].1 + 8, frag.len() - 100);

        // trun: buscar el data_offset y comprobar que apunta al inicio del
        // payload del mdat.
        let pos = frag.windows(4).position(|w| w == b"trun").unwrap();
        let offset = u32::from_be_bytes([
            frag[pos + 12],
            frag[pos + 13],
            frag[pos + 14],
            frag[pos + 15],
        ]) as usize;
        assert_eq!(offset, top[0].1 + 8);
        assert_eq!(&frag[offset..offset + 100], &sample[..]);
        assert_eq!(m.dts(), 3600);
    }

    #[test]
    fn sample_skips_access_units() {
        let nals = vec![
            vec![0x09, 0x10],
            vec![0x67, 0x64],
            vec![0x65, 0xaa, 0xbb],
        ];
        let s = sample_from_nals(&nals);
        assert_eq!(s.len(), 4 + 2 + 4 + 3);
        assert_eq!(&s[..4], &[0, 0, 0, 2]);
        assert_eq!(s[4], 0x67);
    }
}
