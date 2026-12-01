//! Time cover decoding on the box: libjpeg-turbo (RGB, RGBA, 1/8 for the mean colour) against
//! zune-jpeg, over a directory of JPEGs (e.g. ~/.local/share/neomaster/covers/jpeg512).
//!
//!     cover_bench <dir> [max files]

use std::time::{Duration, Instant};

use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: cover_bench <dir> [max files]");
    let max: usize = args.next().map_or(50, |n| n.parse().expect("max files"));
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("reading the directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "jpg"))
        .collect();
    files.sort();
    files.truncate(max);
    let jpegs: Vec<Vec<u8>> = files.iter().map(|p| std::fs::read(p).expect("reading a cover")).collect();
    println!("{} covers from {dir}", jpegs.len());

    let time = |name: &str, f: &dyn Fn(&[u8]) -> usize| {
        // one warm-up pass, then the timed one
        jpegs.iter().for_each(|j| {
            f(j);
        });
        let mut all = Vec::new();
        for j in &jpegs {
            let t = Instant::now();
            std::hint::black_box(f(j));
            all.push(t.elapsed());
        }
        all.sort();
        let mean = all.iter().sum::<Duration>() / all.len().max(1) as u32;
        let p = |q: f64| all[((all.len() - 1) as f64 * q) as usize];
        println!("{name:<28} mean {mean:>9.2?}  median {:>9.2?}  p90 {:>9.2?}  max {:>9.2?}", p(0.5), p(0.9), p(1.0));
    };
    time("zune-jpeg RGB", &|j| {
        let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
        zune_jpeg::JpegDecoder::new_with_options(j, opts).decode().map_or(0, |d| d.len())
    });
    time("zune-jpeg RGB + RGBA pass", &|j| {
        let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
        let rgb = zune_jpeg::JpegDecoder::new_with_options(j, opts).decode().unwrap_or_default();
        rgb.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect::<Vec<u8>>().len()
    });
    time("turbo RGB", &|j| jpeg::decode(j, jpeg::Format::Rgb).map_or(0, |i| i.data.len()));
    time("turbo RGBA", &|j| jpeg::decode(j, jpeg::Format::Rgba).map_or(0, |i| i.data.len()));
    time("turbo RGBA at >= half", &|j| {
        let (w, _) = jpeg::dimensions(j).unwrap_or((2, 2));
        jpeg::decode_at_least(j, jpeg::Format::Rgba, w / 2).map_or(0, |i| i.data.len())
    });
    time("turbo RGB 1/8 (mean colour)", &|j| jpeg::decode_at_least(j, jpeg::Format::Rgb, 1).map_or(0, |i| i.data.len()));
}
