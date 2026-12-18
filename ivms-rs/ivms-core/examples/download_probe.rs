//! Sonda temporal: mide el arranque de `ContentMgmt/download` y el PTS inicial.
use ivms_core::ps::Demuxer;
use ivms_core::IsapiClient;
use std::time::Instant;

fn main() {
    let password = std::env::var("IVMS_PASSWORD").expect("IVMS_PASSWORD");
    let uri = std::env::args()
        .nth(1)
        .expect("uso: download_probe <playbackURI>");
    let client = IsapiClient::new("192.168.1.64", 80, "admin", &password, false).unwrap();

    let start = Instant::now();
    let mut first = None;
    let mut bytes = 0u64;
    let mut demux = Demuxer::new();
    let mut frames = Vec::new();
    let mut shown = 0;

    let total = client
        .download(&uri, |chunk| {
            if first.is_none() {
                first = Some(start.elapsed().as_secs_f64());
            }
            bytes += chunk.len() as u64;
            demux.push(chunk, &mut frames);
            for frame in frames.drain(..) {
                if shown < 3 || frame.keyframe && shown < 3 {
                    println!(
                        "frame {} pts={} ({:.2}s del dia si base=2253) key={}",
                        shown,
                        frame.pts,
                        (frame.pts as f64 / 90_000.0) % 86_400.0,
                        frame.keyframe
                    );
                    shown += 1;
                }
            }
            Ok(bytes < 2_000_000)
        })
        .unwrap();
    println!(
        "descarga: primer={:?} total={:.2}s bytes={total}",
        first,
        start.elapsed().as_secs_f64()
    );
}
