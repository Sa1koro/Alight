//! Time thumbnail rendering of one image: cargo run --release --example thumbbench -- <jpg>
use alight_core::media::MediaClass;
use alight_core::thumbs::{self, Source};
fn main() -> anyhow::Result<()> {
    let p = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let src = Source {
        path: &p,
        class: MediaClass::Image,
        proxy: None,
        orientation: None,
    };
    let out = std::env::temp_dir().join("thumbbench.jpg");
    let t = std::time::Instant::now();
    for _ in 0..5 {
        thumbs::render(&src, thumbs::THUMB_EDGE, &out)?;
    }
    println!("scaled: {:.0} ms/img", t.elapsed().as_secs_f64() * 200.0);
    let t = std::time::Instant::now();
    for _ in 0..5 {
        let img = image::ImageReader::open(&p)?.with_guessed_format()?.decode()?;
        let _ = img.thumbnail(480, 480);
    }
    println!("full decode: {:.0} ms/img", t.elapsed().as_secs_f64() * 200.0);
    Ok(())
}
