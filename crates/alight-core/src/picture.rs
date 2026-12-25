//! Turning, straightening, mirroring and cropping a picture without touching its file: the change is
//! a few numbers in the library, applied whenever a thumbnail or preview is made.

use anyhow::{bail, ensure, Result};
use image::{DynamicImage, Rgb, RgbImage};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{db::now, Library};

/// Applied in this order to the picture as it is normally displayed (after EXIF rotation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PictureEdit {
    /// Left and right swapped.
    pub mirror: bool,
    /// Quarter turns clockwise, 0..3.
    pub turn: u8,
    /// Degrees clockwise around the centre, for a level horizon; the frame keeps its size.
    pub angle: f64,
    /// What is kept: left, top, width, height as fractions of the turned picture.
    pub crop: [f64; 4],
}

impl Default for PictureEdit {
    fn default() -> Self {
        PictureEdit {
            mirror: false,
            turn: 0,
            angle: 0.0,
            crop: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

impl PictureEdit {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        s.and_then(|s| serde_json::from_str(s).ok())
    }

    fn check(&self) -> Result<()> {
        let [x, y, w, h] = self.crop;
        ensure!(
            self.turn < 4
                && self.angle.abs() <= 45.0
                && [x, y, w, h].iter().all(|v| v.is_finite())
                && x >= 0.0
                && y >= 0.0
                && w >= 0.01
                && h >= 0.01
                && x + w <= 1.0 + 1e-6
                && y + h <= 1.0 + 1e-6,
            "裁剪范围不对"
        );
        Ok(())
    }

    /// One more quarter turn (clockwise for 1, counter-clockwise for 3) of the result.
    pub fn turned(mut self, by: u8) -> Self {
        for _ in 0..by % 4 {
            let [x, y, w, h] = self.crop;
            self.crop = [1.0 - y - h, x, h, w].map(|v| v.clamp(0.0, 1.0));
            self.turn = (self.turn + 1) % 4;
        }
        self
    }

    /// Size of the result for a picture that is displayed at `w` x `h`.
    pub fn size(&self, w: i64, h: i64) -> (i64, i64) {
        let (w, h) = if self.turn % 2 == 1 { (h, w) } else { (w, h) };
        let px = |v: i64, k: f64| ((v as f64 * k).round() as i64).max(1);
        (px(w, self.crop[2]), px(h, self.crop[3]))
    }

    /// The long side a picture must be decoded at for the result to have `edge` pixels.
    pub fn source_edge(&self, edge: u32) -> u32 {
        let k = self.crop[2].min(self.crop[3]).clamp(0.01, 1.0);
        (edge as f64 / k).min(u32::MAX as f64) as u32
    }

    pub fn apply(&self, mut img: DynamicImage) -> DynamicImage {
        if self.mirror {
            img = img.fliph();
        }
        img = match self.turn % 4 {
            1 => img.rotate90(),
            2 => img.rotate180(),
            3 => img.rotate270(),
            _ => img,
        };
        let (w, h) = (img.width(), img.height());
        let (cw, ch) = self.size_turned(w, h);
        let (x0, y0) = (self.crop[0] * w as f64, self.crop[1] * h as f64);
        if self.angle.abs() < 0.01 {
            let x = (x0.round() as u32).min(w - cw);
            let y = (y0.round() as u32).min(h - ch);
            return if (cw, ch) == (w, h) {
                img
            } else {
                img.crop_imm(x, y, cw, ch)
            };
        }
        // Every pixel of the result is looked up in the picture, turned back around the centre.
        let src = img.into_rgb8();
        let (sin, cos) = (-self.angle).to_radians().sin_cos();
        let (mx, my) = (w as f64 / 2.0, h as f64 / 2.0);
        let out = RgbImage::from_fn(cw, ch, |px, py| {
            let (dx, dy) = (x0 + px as f64 + 0.5 - mx, y0 + py as f64 + 0.5 - my);
            smooth(&src, mx + dx * cos - dy * sin - 0.5, my + dx * sin + dy * cos - 0.5)
        });
        DynamicImage::ImageRgb8(out)
    }

    fn size_turned(&self, w: u32, h: u32) -> (u32, u32) {
        let px = |v: u32, k: f64| ((v as f64 * k).round() as u32).clamp(1, v);
        (px(w, self.crop[2]), px(h, self.crop[3]))
    }
}

/// Bilinear lookup; the edge pixels go on outside the picture.
fn smooth(img: &RgbImage, x: f64, y: f64) -> Rgb<u8> {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let (fx, fy) = (x.floor(), y.floor());
    let (kx, ky) = (x - fx, y - fy);
    let at = |dx: i64, dy: i64| {
        let px = (fx as i64 + dx).clamp(0, w - 1) as u32;
        let py = (fy as i64 + dy).clamp(0, h - 1) as u32;
        img.get_pixel(px, py).0
    };
    let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    Rgb(std::array::from_fn(|i| {
        let top = a[i] as f64 * (1.0 - kx) + b[i] as f64 * kx;
        let low = c[i] as f64 * (1.0 - kx) + d[i] as f64 * kx;
        (top * (1.0 - ky) + low * ky).round() as u8
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureChange {
    Set(PictureEdit),
    /// Quarter turns clockwise on top of what is there.
    Turn(u8),
    /// The picture as it is in the file.
    Reset,
}

impl Library {
    /// Change how these photos are shown. Videos and 360° pictures are left out. Returns how many changed.
    pub fn edit_pictures(&self, ids: &[i64], change: &PictureChange) -> Result<usize> {
        if let PictureChange::Set(e) = change {
            e.check()?;
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let mut changed = 0;
        let mut photos = 0;
        for &id in ids {
            let old: Option<Option<String>> = tx
                .prepare_cached("SELECT picture_edit FROM asset WHERE id = ?1 AND kind IN ('photo', 'live')")?
                .query_row([id], |r| r.get(0))
                .optional()?;
            let Some(old) = old else { continue };
            photos += 1;
            let edit = match change {
                PictureChange::Set(e) => e.clone(),
                PictureChange::Turn(n) => PictureEdit::parse(old.as_deref()).unwrap_or_default().turned(*n),
                PictureChange::Reset => PictureEdit::default(),
            };
            let new = (edit != PictureEdit::default())
                .then(|| serde_json::to_string(&edit))
                .transpose()?;
            if new == old {
                continue;
            }
            tx.prepare_cached(
                "UPDATE asset SET picture_edit = ?2, updated_at = ?3,
                   thumb_status = CASE WHEN thumb_status = 'cloud' THEN 'cloud' ELSE 'pending' END WHERE id = ?1",
            )?
            .execute(params![id, new, now()])?;
            changed += 1;
        }
        if photos == 0 && !ids.is_empty() {
            bail!("只有照片能旋转和裁剪，视频和 360° 素材不行");
        }
        tx.commit()?;
        if changed > 0 {
            // Browsers keep thumbnails by address.
            self.previews_changed()?;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 x 20, a red block in the top left corner.
    fn picture() -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(40, 20, |x, y| {
            Rgb(if x < 10 && y < 10 { [255, 0, 0] } else { [0, 0, 255] })
        }))
    }
    fn red(img: &DynamicImage, x: u32, y: u32) -> bool {
        img.to_rgb8().get_pixel(x, y).0[0] > 128
    }

    #[test]
    fn turns_mirrors_and_crops() {
        let base = PictureEdit::default();
        assert_eq!(base.apply(picture()), picture());

        let right = base.clone().turned(1);
        let img = right.apply(picture());
        assert_eq!((img.width(), img.height()), (20, 40));
        assert!(red(&img, 15, 5) && !red(&img, 5, 5));
        assert_eq!(right.size(4000, 2000), (2000, 4000));

        let mirrored = PictureEdit {
            mirror: true,
            ..Default::default()
        };
        assert!(red(&mirrored.apply(picture()), 35, 5));

        // The block alone, and the same after another turn: the crop turns along.
        let block = PictureEdit {
            crop: [0.0, 0.0, 0.25, 0.5],
            ..Default::default()
        };
        for by in 0..4 {
            let img = block.clone().turned(by).apply(picture());
            assert_eq!((img.width(), img.height()), (10, 10));
            assert!(red(&img, 0, 0) && red(&img, 9, 9), "turned {by}");
        }
        assert_eq!(block.clone().turned(4), block);
        assert_eq!(block.source_edge(300), 1200);
    }

    #[test]
    fn straightens_clockwise() {
        // The block is up and to the left of the centre; clockwise takes it up and to the right.
        let e = PictureEdit {
            angle: 45.0,
            ..Default::default()
        };
        let square = DynamicImage::ImageRgb8(RgbImage::from_fn(40, 40, |x, y| {
            Rgb(if (8..14).contains(&x) && (8..14).contains(&y) {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            })
        }));
        let img = e.apply(square);
        assert_eq!((img.width(), img.height()), (40, 40));
        assert!(red(&img, 20, 8) && !red(&img, 11, 11));
    }
}
