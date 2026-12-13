//! Render thumbnails of the given files and time them:
//! cargo run --release --example thumbbench -- <out dir> <file>...
use alight_core::media;
use alight_core::thumbs::{self, Source};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out_dir = std::path::PathBuf::from(args.next().expect("output folder"));
    std::fs::create_dir_all(&out_dir)?;
    for arg in args {
        let p = std::path::PathBuf::from(&arg);
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (_, ext) = alight_core::paths::split_name(&name);
        let src = Source::new(&p, media::classify(&ext.to_lowercase()));
        for (label, edge) in [("thumb", thumbs::THUMB_EDGE), ("preview", thumbs::PREVIEW_EDGE)] {
            let out = out_dir.join(format!("{name}.{label}.jpg"));
            let t = std::time::Instant::now();
            match thumbs::render(&src, edge, &out) {
                Ok((w, h)) => println!(
                    "{name}: {label} {w}x{h} in {:.0} ms",
                    t.elapsed().as_secs_f64() * 1000.0
                ),
                Err(e) => println!("{name}: {label} FAILED: {e:#}"),
            }
        }
    }
    Ok(())
}
