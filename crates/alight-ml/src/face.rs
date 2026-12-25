//! Faces: where they are (RetinaFace / SCRFD) and a vector per face that is close for the same person
//! (ArcFace). Models from InsightFace's `buffalo_l`, as Immich publishes them.

use std::path::Path;

use anyhow::{ensure, Result};
use image::imageops::{self, FilterType};
use image::RgbImage;
use ort::session::Session;
use ort::value::TensorRef;

use crate::runtime::{err, Runtime};

/// Side of the square the detector looks at.
const SIDE: u32 = 640;
const MIN_SCORE: f32 = 0.7;
const OVERLAP: f32 = 0.4;
/// Smaller faces (pixels in the picture given) say too little about who it is.
const MIN_FACE: f32 = 28.0;

#[derive(Debug, Clone)]
pub struct Face {
    /// Left, top, right, bottom in pixels of the picture given.
    pub rect: [f32; 4],
    pub score: f32,
    /// Eyes, nose, corners of the mouth.
    points: [[f32; 2]; 5],
    pub vector: Vec<f32>,
}

pub struct Faces {
    detector: Session,
    recogniser: Session,
    pub gpu: bool,
}

impl Faces {
    pub fn open(rt: &Runtime, model_dir: &Path, gpu: bool) -> Result<Self> {
        let (detector, a) = rt.open(&model_dir.join("detection/model.onnx"), gpu, &[])?;
        let (recogniser, b) = rt.open(&model_dir.join("recognition/model.onnx"), gpu, &[])?;
        ensure!(detector.outputs().len() == 9, "人脸检测模型的格式不对");
        Ok(Faces {
            detector,
            recogniser,
            gpu: a && b,
        })
    }

    pub fn find(&mut self, img: &RgbImage) -> Result<Vec<Face>> {
        let mut faces = self.detect(img)?;
        for f in &mut faces {
            let chip = align(img, &f.points);
            let px = plane(&chip, 127.5);
            let t = TensorRef::from_array_view(([1i64, 3, 112, 112], &px[..])).map_err(err)?;
            let name = self.recogniser.inputs()[0].name().to_string();
            let out = self.recogniser.run(ort::inputs![name => t]).map_err(err)?;
            let v = out[0].try_extract_tensor::<f32>().map_err(err)?.1;
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
            f.vector = v.iter().map(|x| x / n).collect();
        }
        Ok(faces)
    }

    fn detect(&mut self, img: &RgbImage) -> Result<Vec<Face>> {
        let k = SIDE as f32 / img.width().max(img.height()) as f32;
        let w = ((img.width() as f32 * k) as u32).clamp(1, SIDE);
        let h = ((img.height() as f32 * k) as u32).clamp(1, SIDE);
        let mut square = RgbImage::new(SIDE, SIDE);
        imageops::replace(&mut square, &imageops::resize(img, w, h, FilterType::Triangle), 0, 0);
        let px = plane(&square, 128.0);
        let t = TensorRef::from_array_view(([1i64, 3, SIDE as i64, SIDE as i64], &px[..])).map_err(err)?;
        let name = self.detector.inputs()[0].name().to_string();
        let out = self.detector.run(ort::inputs![name => t]).map_err(err)?;
        let mut all = Vec::new();
        for (i, stride) in [8u32, 16, 32].into_iter().enumerate() {
            let get = |j: usize| -> Result<&[f32]> { Ok(out[j].try_extract_tensor::<f32>().map_err(err)?.1) };
            decode(get(i)?, get(i + 3)?, get(i + 6)?, stride, k, &mut all)?;
        }
        let mut faces = suppress(all);
        faces.retain(|f| (f.rect[2] - f.rect[0]).min(f.rect[3] - f.rect[1]) >= MIN_FACE);
        Ok(faces)
    }
}

/// Two anchors per cell; distances from the cell's corner to the sides and points, in strides.
fn decode(scores: &[f32], boxes: &[f32], points: &[f32], stride: u32, k: f32, out: &mut Vec<Face>) -> Result<()> {
    let cells = SIDE / stride;
    let n = (cells * cells * 2) as usize;
    ensure!(
        scores.len() == n && boxes.len() == n * 4 && points.len() == n * 10,
        "人脸检测模型的格式不对"
    );
    let s = stride as f32;
    for (i, &score) in scores.iter().enumerate().filter(|(_, v)| **v >= MIN_SCORE) {
        let cell = i as u32 / 2;
        let (cx, cy) = ((cell % cells) as f32 * s, (cell / cells) as f32 * s);
        let b = &boxes[i * 4..][..4];
        let p = &points[i * 10..][..10];
        out.push(Face {
            rect: [
                (cx - b[0] * s) / k,
                (cy - b[1] * s) / k,
                (cx + b[2] * s) / k,
                (cy + b[3] * s) / k,
            ],
            score,
            points: std::array::from_fn(|j| [(cx + p[j * 2] * s) / k, (cy + p[j * 2 + 1] * s) / k]),
            vector: Vec::new(),
        });
    }
    Ok(())
}

/// Of boxes that cover the same face, keep the most certain one.
fn suppress(mut all: Vec<Face>) -> Vec<Face> {
    all.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut keep: Vec<Face> = Vec::new();
    for f in all {
        if keep.iter().all(|k| overlap(&k.rect, &f.rect) <= OVERLAP) {
            keep.push(f);
        }
    }
    keep
}

/// Shared area over joint area.
pub fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = |r: &[f32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    let joint = area(a) + area(b) - w * h;
    if joint > 0.0 {
        w * h / joint
    } else {
        0.0
    }
}

fn plane(img: &RgbImage, std: f32) -> Vec<f32> {
    crate::clip::chw(img, [0.5; 3], [std / 255.0; 3])
}

/// Where the five points are in the pictures the recogniser was trained on.
const TEMPLATE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// Turn, scale and move so that the points lie on the template (least squares), as 112 x 112 pixels.
fn align(img: &RgbImage, points: &[[f32; 2]; 5]) -> RgbImage {
    let mean = |p: &[[f32; 2]; 5]| {
        let s = p.iter().fold([0.0; 2], |s, q| [s[0] + q[0], s[1] + q[1]]);
        [s[0] / 5.0, s[1] / 5.0]
    };
    let (mt, mp) = (mean(&TEMPLATE), mean(points));
    // The map from template to picture: x' = a x - b y + c, y' = b x + a y + d.
    let (mut a, mut b, mut n) = (0.0, 0.0, 0.0);
    for (t, p) in TEMPLATE.iter().zip(points) {
        let (tx, ty) = (t[0] - mt[0], t[1] - mt[1]);
        let (px, py) = (p[0] - mp[0], p[1] - mp[1]);
        a += tx * px + ty * py;
        b += tx * py - ty * px;
        n += tx * tx + ty * ty;
    }
    let (a, b) = (a / n, b / n);
    RgbImage::from_fn(112, 112, |x, y| {
        let (x, y) = (x as f32 - mt[0], y as f32 - mt[1]);
        crate::ocr::sample(img, mp[0] + a * x - b * y, mp[1] + b * x + a * y, false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_the_points_on_the_template() {
        // Points of a face that is three times as large, a quarter turn clockwise and moved.
        let points = TEMPLATE.map(|[x, y]| [400.0 - 3.0 * y, 50.0 + 3.0 * x]);
        let mut img = RgbImage::new(500, 500);
        for p in &points {
            for dx in -4i32..=4 {
                for dy in -4i32..=4 {
                    img.put_pixel(
                        (p[0] as i32 + dx) as u32,
                        (p[1] as i32 + dy) as u32,
                        image::Rgb([255; 3]),
                    );
                }
            }
        }
        let chip = align(&img, &points);
        for t in &TEMPLATE {
            assert!(
                chip.get_pixel(t[0].round() as u32, t[1].round() as u32).0[0] > 200,
                "{t:?}"
            );
        }
        assert_eq!(chip.get_pixel(5, 5).0[0], 0);
    }

    #[test]
    fn reads_the_detector() {
        let cells = (SIDE / 32) as usize;
        let n = cells * cells * 2;
        let (mut s, mut b, p) = (vec![0.0; n], vec![0.0; n * 4], vec![0.5; n * 10]);
        // Both anchors of the cell at column 3, row 2, and a weaker one next to it.
        let at = (2 * cells + 3) * 2;
        for (i, score) in [(at, 0.8), (at + 1, 0.95), (at + 2, 0.75)] {
            s[i] = score;
            b[i * 4..][..4].copy_from_slice(&[2.0; 4]);
        }
        let mut all = Vec::new();
        decode(&s, &b, &p, 32, 0.5, &mut all).unwrap();
        assert_eq!(all.len(), 3);
        let kept = suppress(all);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].score, 0.95);
        assert_eq!(kept[0].rect, [64.0, 0.0, 320.0, 256.0]);
        assert!(decode(&s[1..], &b, &p, 32, 0.5, &mut Vec::new()).is_err());
    }
}
