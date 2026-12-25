//! Text in pictures with PP-OCR models: one finds the lines, one reads them.

use std::path::Path;

use anyhow::{ensure, Context, Result};
use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage};
use ort::session::Session;
use ort::value::TensorRef;

use crate::runtime::{err, Runtime};

/// The finder gets one of two fixed sizes (GPU programs are built per size).
const LONG: u32 = 1280;
const SHORT: u32 = 960;
const HEIGHT: u32 = 48;
/// Widths the reader gets; a line is padded to the next one.
const WIDTHS: [u32; 4] = [160, 320, 640, 1280];
const PIXEL: f32 = 0.3;
const BOX: f32 = 0.5;
const GROW: f32 = 1.6;
const MIN_READ: f32 = 0.6;
const MAX_LINES: usize = 300;

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub score: f32,
    /// Corners clockwise from the start of the text, in pixels of the picture given.
    pub corners: [[f32; 2]; 4],
}

pub struct Ocr {
    finder: Session,
    reader: Session,
    /// Index 0 is "nothing here".
    chars: Vec<String>,
    pub gpu: bool,
}

impl Ocr {
    pub fn open(rt: &Runtime, model_dir: &Path, gpu: bool) -> Result<Self> {
        let (finder, a) = rt.open(&model_dir.join("det.onnx"), gpu, &[])?;
        let (reader, b) = rt.open(&model_dir.join("rec.onnx"), gpu, &[])?;
        let list = reader
            .metadata()
            .map_err(err)?
            .custom("character")
            .context("文字识别模型里没有字表")?;
        let mut chars = vec![String::new()];
        chars.extend(list.lines().map(String::from));
        chars.push(" ".into());
        Ok(Ocr {
            finder,
            reader,
            chars,
            gpu: a && b,
        })
    }

    /// Lines from top to bottom.
    pub fn read(&mut self, img: &RgbImage) -> Result<Vec<Line>> {
        let mut out = Vec::new();
        // Long screenshots go through in pieces, or their text would be too small to read.
        let (w, h) = img.dimensions();
        let piece = (w as f32 * 2.0) as u32;
        if h > w * 3 && piece > 0 {
            for y in (0..h).step_by(piece as usize).take(12) {
                let part = imageops::crop_imm(img, 0, y, w, piece.min(h - y)).to_image();
                for mut l in self.read_piece(&part)? {
                    l.corners.iter_mut().for_each(|c| c[1] += y as f32);
                    out.push(l);
                }
            }
        } else {
            out = self.read_piece(img)?;
        }
        Ok(out)
    }

    fn read_piece(&mut self, img: &RgbImage) -> Result<Vec<Line>> {
        let mut lines = Vec::new();
        for corners in self.find(img)?.into_iter().take(MAX_LINES) {
            let strip = cut(img, &corners);
            let (text, score) = self.read_line(&strip)?;
            // A lone letter or digit is nearly always a round or straight thing in the picture.
            let lone = text.trim().len() < 2;
            if score >= MIN_READ && !lone {
                lines.push(Line {
                    text: text.trim().to_string(),
                    score,
                    corners,
                });
            }
        }
        Ok(lines)
    }

    fn find(&mut self, img: &RgbImage) -> Result<Vec<[[f32; 2]; 4]>> {
        let (w, h) = img.dimensions();
        if w < 8 || h < 8 {
            return Ok(Vec::new());
        }
        let (fw, fh) = if w >= h { (LONG, SHORT) } else { (SHORT, LONG) };
        // Small pictures are enlarged a little: the models expect text of a readable size.
        let k = (fw as f32 / w as f32).min(fh as f32 / h as f32).min(2.0);
        let (rw, rh) = (
            ((w as f32 * k).round() as u32).clamp(1, fw),
            ((h as f32 * k).round() as u32).clamp(1, fh),
        );
        let mut page = RgbImage::new(fw, fh);
        imageops::replace(&mut page, &imageops::resize(img, rw, rh, FilterType::Triangle), 0, 0);
        let px = bgr(&page, fw);
        let t = TensorRef::from_array_view(([1i64, 3, fh as i64, fw as i64], &px[..])).map_err(err)?;
        let name = self.finder.inputs()[0].name().to_string();
        let out = self.finder.run(ort::inputs![name => t]).map_err(err)?;
        let map = out[0].try_extract_tensor::<f32>().map_err(err)?.1;
        ensure!(map.len() == (fw * fh) as usize, "文字检测模型的格式不对");
        let mut boxes = regions(map, fw as usize, fh as usize);
        for b in &mut boxes {
            for c in b.iter_mut() {
                c[0] = (c[0] / k).clamp(0.0, w as f32);
                c[1] = (c[1] / k).clamp(0.0, h as f32);
            }
        }
        Ok(in_order(boxes))
    }

    fn read_line(&mut self, strip: &RgbImage) -> Result<(String, f32)> {
        let w = (strip.width() as f32 * HEIGHT as f32 / strip.height() as f32).ceil() as u32;
        let max = WIDTHS[WIDTHS.len() - 1];
        let w = w.clamp(8, max);
        let full = WIDTHS.into_iter().find(|x| *x >= w).unwrap_or(max);
        let px = bgr(&imageops::resize(strip, w, HEIGHT, FilterType::Triangle), full);
        let t = TensorRef::from_array_view(([1i64, 3, HEIGHT as i64, full as i64], &px[..])).map_err(err)?;
        let name = self.reader.inputs()[0].name().to_string();
        let out = self.reader.run(ort::inputs![name => t]).map_err(err)?;
        let (shape, v) = out[0].try_extract_tensor::<f32>().map_err(err)?;
        let classes = *shape.last().context("文字识别模型的格式不对")? as usize;
        ensure!(classes == self.chars.len(), "文字识别模型的字表对不上");
        Ok(spell(v, &self.chars))
    }
}

/// Channels first, blue green red, -1..1, padded on the right with zeros to `width`.
fn bgr(img: &RgbImage, width: u32) -> Vec<f32> {
    let n = (width * img.height()) as usize;
    let mut out = vec![0f32; n * 3];
    for (x, y, p) in img.enumerate_pixels() {
        for c in 0..3 {
            out[c * n + (y * width + x) as usize] = p.0[2 - c] as f32 / 127.5 - 1.0;
        }
    }
    out
}

/// The best character of every step, without repeats and gaps, and how certain they are.
fn spell(steps: &[f32], chars: &[String]) -> (String, f32) {
    let (mut text, mut sum, mut n, mut last) = (String::new(), 0.0, 0, 0);
    for step in steps.chunks_exact(chars.len()) {
        let (i, p) = step
            .iter()
            .enumerate()
            .fold((0, f32::MIN), |m, (i, v)| if *v > m.1 { (i, *v) } else { m });
        if i != 0 && i != last {
            text.push_str(&chars[i]);
            sum += p;
            n += 1;
        }
        last = i;
    }
    (text, if n == 0 { 0.0 } else { sum / n as f32 })
}

/// Connected patches of "text" pixels, as rectangles at any angle.
fn regions(map: &[f32], w: usize, h: usize) -> Vec<[[f32; 2]; 4]> {
    // Two by two dilation joins strokes that nearly touch.
    let on = |x: usize, y: usize| map[y * w + x] > PIXEL;
    let mut mask = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            mask[y * w + x] =
                on(x, y) || (x > 0 && on(x - 1, y)) || (y > 0 && on(x, y - 1)) || (x > 0 && y > 0 && on(x - 1, y - 1));
        }
    }
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !mask[start] {
            continue;
        }
        mask[start] = false;
        stack.push(start);
        // Only the ends of each row matter for the outline.
        let mut rows: std::collections::BTreeMap<usize, (usize, usize)> = Default::default();
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            let r = rows.entry(y).or_insert((x, x));
            *r = (r.0.min(x), r.1.max(x));
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    if std::mem::take(&mut mask[ny * w + nx]) {
                        stack.push(ny * w + nx);
                    }
                }
            }
        }
        let points: Vec<[f32; 2]> = rows
            .iter()
            .flat_map(|(y, (a, b))| [[*a as f32, *y as f32], [*b as f32, *y as f32]])
            .collect();
        let Some(r) = smallest_rect(&points) else { continue };
        if r.w.min(r.h) < 3.0 || r.mean(map, w, h) < BOX {
            continue;
        }
        let d = r.w * r.h * GROW / (2.0 * (r.w + r.h));
        out.push(upright(
            Rect {
                w: r.w + 2.0 * d,
                h: r.h + 2.0 * d,
                ..r
            }
            .corners(),
        ));
    }
    out
}

#[derive(Clone, Copy)]
struct Rect {
    c: [f32; 2],
    /// Direction of `w`.
    u: [f32; 2],
    w: f32,
    h: f32,
}

impl Rect {
    fn corners(&self) -> [[f32; 2]; 4] {
        let v = [-self.u[1], self.u[0]];
        [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].map(|(a, b)| {
            [
                self.c[0] + self.u[0] * self.w * a + v[0] * self.h * b,
                self.c[1] + self.u[1] * self.w * a + v[1] * self.h * b,
            ]
        })
    }
    fn mean(&self, map: &[f32], w: usize, h: usize) -> f32 {
        let (mut sum, mut n) = (0.0, 0);
        let v = [-self.u[1], self.u[0]];
        let steps = |l: f32| (l.ceil() as i32).max(1);
        let (nw, nh) = (steps(self.w), steps(self.h));
        for i in 0..nw {
            for j in 0..nh {
                let a = ((i as f32 + 0.5) / nw as f32 - 0.5) * self.w;
                let b = ((j as f32 + 0.5) / nh as f32 - 0.5) * self.h;
                let x = (self.c[0] + self.u[0] * a + v[0] * b).round() as i32;
                let y = (self.c[1] + self.u[1] * a + v[1] * b).round() as i32;
                if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                    sum += map[y as usize * w + x as usize];
                    n += 1;
                }
            }
        }
        sum / n.max(1) as f32
    }
}

/// The rectangle of least area around the points: one of its sides lies on their outline.
fn smallest_rect(points: &[[f32; 2]]) -> Option<Rect> {
    let hull = hull(points);
    if hull.len() < 3 {
        return None;
    }
    let mut best: Option<Rect> = None;
    for (i, p) in hull.iter().enumerate() {
        let q = hull[(i + 1) % hull.len()];
        let len = (q[0] - p[0]).hypot(q[1] - p[1]);
        if len == 0.0 {
            continue;
        }
        let u = [(q[0] - p[0]) / len, (q[1] - p[1]) / len];
        let v = [-u[1], u[0]];
        let range = |d: [f32; 2]| {
            hull.iter().fold((f32::MAX, f32::MIN), |(lo, hi), r| {
                let t = r[0] * d[0] + r[1] * d[1];
                (lo.min(t), hi.max(t))
            })
        };
        let ((a0, a1), (b0, b1)) = (range(u), range(v));
        let (w, h) = (a1 - a0, b1 - b0);
        if best.is_none_or(|b| w * h < b.w * b.h) {
            let (a, b) = ((a0 + a1) / 2.0, (b0 + b1) / 2.0);
            best = Some(Rect {
                c: [u[0] * a + v[0] * b, u[1] * a + v[1] * b],
                u,
                w,
                h,
            });
        }
    }
    best
}

fn hull(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut p = points.to_vec();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    let half = |it: &mut dyn Iterator<Item = [f32; 2]>| {
        let mut h: Vec<[f32; 2]> = Vec::new();
        for c in it {
            while h.len() >= 2 {
                let (a, b) = (h[h.len() - 2], h[h.len() - 1]);
                if (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.0 {
                    break;
                }
                h.pop();
            }
            h.push(c);
        }
        h.pop();
        h
    };
    let mut out = half(&mut p.iter().copied());
    out.extend(half(&mut p.iter().rev().copied()));
    out
}

/// Corners in the order top left, top right, bottom right, bottom left.
fn upright(mut c: [[f32; 2]; 4]) -> [[f32; 2]; 4] {
    c.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let (l, r) = c.split_at_mut(2);
    l.sort_by(|a, b| a[1].total_cmp(&b[1]));
    r.sort_by(|a, b| a[1].total_cmp(&b[1]));
    [l[0], r[0], r[1], l[1]]
}

/// Top to bottom; boxes at nearly the same height from left to right.
fn in_order(mut boxes: Vec<[[f32; 2]; 4]>) -> Vec<[[f32; 2]; 4]> {
    boxes.sort_by(|a, b| a[0][1].total_cmp(&b[0][1]));
    let mut out: Vec<[[f32; 2]; 4]> = Vec::with_capacity(boxes.len());
    let mut line = 0;
    for b in boxes {
        let height = (b[3][1] - b[0][1]).abs();
        if out.get(line).is_some_and(|f| b[0][1] - f[0][1] > height * 0.5) {
            out[line..].sort_by(|a, b| a[0][0].total_cmp(&b[0][0]));
            line = out.len();
        }
        out.push(b);
    }
    out[line..].sort_by(|a, b| a[0][0].total_cmp(&b[0][0]));
    out
}

/// The line as a straight strip; upright strips are laid on their side, as the reader expects.
fn cut(img: &RgbImage, c: &[[f32; 2]; 4]) -> RgbImage {
    let len = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let w = len(c[0], c[1]).max(len(c[2], c[3])).round().max(1.0);
    let h = len(c[0], c[3]).max(len(c[1], c[2])).round().max(1.0);
    // Reading much more than the reader's height only costs time and adds noise.
    let k = (HEIGHT as f32 * 1.5 / h.min(w)).min(1.0);
    let (ow, oh) = (((w * k) as u32).max(1), ((h * k) as u32).max(1));
    let strip = RgbImage::from_fn(ow, oh, |x, y| {
        let (a, b) = ((x as f32 + 0.5) / ow as f32, (y as f32 + 0.5) / oh as f32);
        let at = |i: usize| {
            let top = c[0][i] + (c[1][i] - c[0][i]) * a;
            let low = c[3][i] + (c[2][i] - c[3][i]) * a;
            top + (low - top) * b - 0.5
        };
        sample(img, at(0), at(1), true)
    });
    if h / w >= 1.5 {
        imageops::rotate270(&strip)
    } else {
        strip
    }
}

/// Between the pixels. Outside the picture: its edge goes on, or black.
pub(crate) fn sample(img: &RgbImage, x: f32, y: f32, edge: bool) -> Rgb<u8> {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let (fx, fy) = (x.floor(), y.floor());
    let (kx, ky) = (x - fx, y - fy);
    let at = |dx: i32, dy: i32| {
        let (px, py) = (fx as i32 + dx, fy as i32 + dy);
        if !edge && (px < 0 || py < 0 || px >= w || py >= h) {
            return [0; 3];
        }
        img.get_pixel(px.clamp(0, w - 1) as u32, py.clamp(0, h - 1) as u32).0
    };
    let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    Rgb(std::array::from_fn(|i| {
        let top = a[i] as f32 * (1.0 - kx) + b[i] as f32 * kx;
        let low = c[i] as f32 * (1.0 - kx) + d[i] as f32 * kx;
        (top * (1.0 - ky) + low * ky).round() as u8
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_slanted_boxes() {
        // A 60 x 10 bar, turned by 20 degrees around (60, 50).
        let (w, h) = (128usize, 96usize);
        let (sin, cos) = 20f32.to_radians().sin_cos();
        let map: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 - 60.0, (i / w) as f32 - 50.0);
                let (a, b) = (x * cos + y * sin, -x * sin + y * cos);
                f32::from(a.abs() < 30.0 && b.abs() < 5.0) * 0.9
            })
            .collect();
        let r = regions(&map, w, h);
        assert_eq!(r.len(), 1);
        let [tl, tr, br, bl] = r[0];
        let angle = (tr[1] - tl[1]).atan2(tr[0] - tl[0]).to_degrees();
        assert!((angle - 20.0).abs() < 3.0, "{angle}");
        // Grown by area * 1.6 / perimeter (about 6.9) on every side.
        let len = (tr[0] - tl[0]).hypot(tr[1] - tl[1]);
        let height = (bl[0] - tl[0]).hypot(bl[1] - tl[1]);
        assert!(
            (len - 74.0).abs() < 4.0 && (height - 24.0).abs() < 4.0,
            "{len} {height}"
        );
        assert!(br[0] > bl[0]);
    }

    #[test]
    fn spells_without_repeats() {
        let chars: Vec<String> = ["", "你", "好", " "].map(String::from).to_vec();
        let step = |i: usize| (0..4).map(move |j| if i == j { 0.9 } else { 0.0 });
        let v: Vec<f32> = [0, 1, 1, 0, 2, 0, 2].into_iter().flat_map(step).collect();
        let (t, s) = spell(&v, &chars);
        assert_eq!(t, "你好好");
        assert!((s - 0.9).abs() < 1e-6);
        assert_eq!(spell(&v[..4], &chars), (String::new(), 0.0));
    }

    #[test]
    fn reads_rows_from_left_to_right() {
        let b = |x: f32, y: f32| [[x, y], [x + 50.0, y], [x + 50.0, y + 20.0], [x, y + 20.0]];
        let o = in_order(vec![b(100.0, 12.0), b(0.0, 60.0), b(0.0, 15.0), b(80.0, 55.0)]);
        let xy: Vec<(f32, f32)> = o.iter().map(|b| (b[0][0], b[0][1])).collect();
        assert_eq!(xy, [(0.0, 15.0), (100.0, 12.0), (0.0, 60.0), (80.0, 55.0)]);
    }
}
