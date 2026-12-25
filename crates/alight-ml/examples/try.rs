//! Try the models on pictures: `cargo run -p alight-ml --example try -- <runtime dir> ocr <model dir> <picture>...`
//! (or `faces`, or `clip` with a sentence as the last argument).

use std::path::Path;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [runtime, what, model, rest @ ..] = &args[..] else {
        anyhow::bail!("usage: try <runtime dir> ocr|faces|clip <model dir> <picture>... [sentence]");
    };
    let rt = alight_ml::Runtime::load(Path::new(runtime))?;
    let model = Path::new(model);
    let open = |p: &String| anyhow::Ok(image::open(p)?.into_rgb8());
    match what.as_str() {
        "ocr" => {
            let mut m = alight_ml::ocr::Ocr::open(rt, model, true)?;
            for p in rest {
                let img = open(p)?;
                let t = Instant::now();
                let lines = m.read(&img)?;
                println!("{p}: {} lines, {:?}, gpu {}", lines.len(), t.elapsed(), m.gpu);
                for l in lines {
                    println!("  {:.2} {} {:?}", l.score, l.text, l.corners[0]);
                }
            }
        }
        "faces" => {
            let mut m = alight_ml::face::Faces::open(rt, model, true)?;
            let mut seen: Vec<(String, Vec<f32>)> = Vec::new();
            for p in rest {
                let img = open(p)?;
                let t = Instant::now();
                let faces = m.find(&img)?;
                println!("{p}: {} faces, {:?}, gpu {}", faces.len(), t.elapsed(), m.gpu);
                for (i, f) in faces.into_iter().enumerate() {
                    println!("  #{i} {:.2} {:?}", f.score, f.rect);
                    for (q, v) in &seen {
                        let d: f32 = v.iter().zip(&f.vector).map(|(a, b)| a * b).sum();
                        println!("     {d:.3} {q}");
                    }
                    seen.push((format!("{p} #{i}"), f.vector));
                }
            }
        }
        _ => {
            let (sentence, pictures) = rest.split_last().ok_or_else(|| anyhow::anyhow!("no sentence"))?;
            let mut text = alight_ml::clip::Textual::open(rt, model)?;
            let q = text.embed(sentence)?;
            let mut m = alight_ml::clip::Visual::open(rt, model, true)?;
            for p in pictures {
                let img = open(p)?;
                let t = Instant::now();
                let v = m.embed(&img)?;
                let d: f32 = v.iter().zip(&q).map(|(a, b)| a * b).sum();
                println!("{d:.4} {p} {:?} gpu {}", t.elapsed(), m.gpu);
            }
        }
    }
    Ok(())
}
