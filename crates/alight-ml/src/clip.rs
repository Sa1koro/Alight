//! CLIP and SigLIP models as Immich publishes them: `visual/` turns a picture and `textual/` a
//! sentence into vectors that are close together when the sentence describes the picture.

use std::path::Path;

use anyhow::{bail, Context, Result};
use image::imageops::{self, FilterType};
use image::RgbImage;
use ort::session::Session;
use ort::value::{TensorElementType, TensorRef, ValueType};
use serde::Deserialize;
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

use crate::runtime::{err, Runtime};

#[derive(Deserialize)]
#[serde(untagged)]
enum Dim {
    Square(u32),
    /// Height, width.
    Both([u32; 2]),
}

#[derive(Deserialize)]
struct Preprocess {
    size: Dim,
    mean: [f32; 3],
    std: [f32; 3],
    #[serde(default)]
    interpolation: String,
    #[serde(default)]
    resize_mode: String,
}

impl Preprocess {
    fn wh(&self) -> (u32, u32) {
        match self.size {
            Dim::Square(s) => (s, s),
            Dim::Both([h, w]) => (w, h),
        }
    }

    fn pixels(&self, img: &RgbImage) -> Vec<f32> {
        let (w, h) = self.wh();
        let filter = match self.interpolation.as_str() {
            "bilinear" => FilterType::Triangle,
            _ => FilterType::CatmullRom,
        };
        let img = if self.resize_mode == "squash" {
            imageops::resize(img, w, h, filter)
        } else {
            // The short side fits; the middle is kept.
            let k = (w as f64 / img.width() as f64).max(h as f64 / img.height() as f64);
            let rw = ((img.width() as f64 * k).round() as u32).max(w);
            let rh = ((img.height() as f64 * k).round() as u32).max(h);
            let r = imageops::resize(img, rw, rh, filter);
            imageops::crop_imm(&r, (rw - w) / 2, (rh - h) / 2, w, h).to_image()
        };
        chw(&img, self.mean, self.std)
    }
}

/// Channels first, red green blue, `(v / 255 - mean) / std`.
pub(crate) fn chw(img: &RgbImage, mean: [f32; 3], std: [f32; 3]) -> Vec<f32> {
    let n = (img.width() * img.height()) as usize;
    let mut out = vec![0f32; n * 3];
    for (i, p) in img.pixels().enumerate() {
        for c in 0..3 {
            out[c * n + i] = (p.0[c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    out
}

fn unit(v: &[f32]) -> Result<Vec<f32>> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !n.is_finite() || n == 0.0 {
        bail!("模型没有给出有效结果");
    }
    Ok(v.iter().map(|x| x / n).collect())
}

pub struct Visual {
    session: Session,
    input: String,
    cfg: Preprocess,
    pub gpu: bool,
}

impl Visual {
    pub fn open(rt: &Runtime, model_dir: &Path, gpu: bool) -> Result<Self> {
        let dir = model_dir.join("visual");
        let cfg = serde_json::from_slice(&std::fs::read(dir.join("preprocess_cfg.json"))?)?;
        let (session, gpu) = rt.open(&dir.join("model.onnx"), gpu, &[])?;
        let input = session.inputs()[0].name().to_string();
        Ok(Visual {
            session,
            input,
            cfg,
            gpu,
        })
    }

    pub fn embed(&mut self, img: &RgbImage) -> Result<Vec<f32>> {
        let (w, h) = self.cfg.wh();
        let px = self.cfg.pixels(img);
        let t = TensorRef::from_array_view(([1i64, 3, h as i64, w as i64], &px[..])).map_err(err)?;
        let out = self.session.run(ort::inputs![self.input.as_str() => t]).map_err(err)?;
        unit(out[0].try_extract_tensor::<f32>().map_err(err)?.1)
    }
}

pub struct Textual {
    session: Session,
    input: String,
    wide: bool,
    tokenizer: Tokenizer,
    canonical: bool,
}

/// What SigLIP was trained on: lower case, no ASCII punctuation, single spaces.
fn canonicalize(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c == '_' { ' ' } else { c })
        .filter(|c| !c.is_ascii_punctuation())
        .collect::<String>()
        .to_lowercase();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Textual {
    /// Always on the CPU: one short sentence at a time, and the graphics memory stays free.
    pub fn open(rt: &Runtime, model_dir: &Path) -> Result<Self> {
        let dir = model_dir.join("textual");
        let json = |p: &Path| -> Result<serde_json::Value> {
            let bytes = std::fs::read(p).with_context(|| format!("读不到 {}", p.display()))?;
            Ok(serde_json::from_slice(&bytes)?)
        };
        let cfg = json(&model_dir.join("config.json"))?;
        let text = &cfg["text_cfg"];
        let length = text["context_length"].as_u64().unwrap_or(77) as usize;
        let mut tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(err)?;
        let pad = json(&dir.join("tokenizer_config.json"))
            .ok()
            .and_then(|c| match &c["pad_token"] {
                serde_json::Value::String(s) => Some(s.clone()),
                v => v["content"].as_str().map(String::from),
            })
            .unwrap_or_else(|| "<pad>".into());
        let pad_id = tokenizer.token_to_id(&pad).unwrap_or(0);
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: length,
                ..Default::default()
            }))
            .map_err(err)?;
        tokenizer.with_padding(Some(PaddingParams {
            strategy: PaddingStrategy::Fixed(length),
            pad_id,
            pad_token: pad,
            ..Default::default()
        }));
        let (session, _) = rt.open(&dir.join("model.onnx"), false, &[])?;
        let first = &session.inputs()[0];
        let input = first.name().to_string();
        let wide = matches!(
            first.dtype(),
            ValueType::Tensor {
                ty: TensorElementType::Int64,
                ..
            }
        );
        Ok(Textual {
            input,
            wide,
            session,
            tokenizer,
            canonical: text["tokenizer_kwargs"]["clean"] == "canonicalize",
        })
    }

    pub fn embed(&mut self, text: &str) -> Result<Vec<f32>> {
        let text = if self.canonical {
            canonicalize(text)
        } else {
            text.trim().to_string()
        };
        let enc = self.tokenizer.encode(text, true).map_err(err)?;
        let shape = [1i64, enc.get_ids().len() as i64];
        let out = if self.wide {
            let ids: Vec<i64> = enc.get_ids().iter().map(|i| *i as i64).collect();
            let t = TensorRef::from_array_view((shape, &ids[..])).map_err(err)?;
            self.session.run(ort::inputs![self.input.as_str() => t])
        } else {
            let ids: Vec<i32> = enc.get_ids().iter().map(|i| *i as i32).collect();
            let t = TensorRef::from_array_view((shape, &ids[..])).map_err(err)?;
            self.session.run(ort::inputs![self.input.as_str() => t])
        }
        .map_err(err)?;
        unit(out[0].try_extract_tensor::<f32>().map_err(err)?.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_text_like_siglip() {
        assert_eq!(canonicalize("  A Dog, on_the   Beach! "), "a dog on the beach");
        assert_eq!(canonicalize("海边的狗"), "海边的狗");
    }

    #[test]
    fn prepares_pictures() {
        let img = RgbImage::from_fn(40, 20, |x, _| image::Rgb([if x < 20 { 0 } else { 255 }, 0, 0]));
        let cfg = |mode: &str| Preprocess {
            size: Dim::Both([10, 10]),
            mean: [0.5; 3],
            std: [0.5; 3],
            interpolation: "bicubic".into(),
            resize_mode: mode.into(),
        };
        // Both halves stay visible either way; green is -1 everywhere.
        for mode in ["squash", "shortest"] {
            let p = cfg(mode).pixels(&img);
            assert_eq!(p.len(), 300);
            assert!(p[0] < -0.9 && p[9] > 0.9 && p[150] == -1.0, "{mode}");
        }
    }
}
