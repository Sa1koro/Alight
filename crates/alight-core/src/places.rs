//! Place names for coordinates, offline: the nearest entry of a built-in GeoNames extract
//! (`data/places.tsv.gz`, made by `scripts/build-places.py`). No coordinate ever leaves the computer.

use std::collections::HashMap;
use std::io::Read;

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::Serialize;

use crate::Library;

const DATA: &[u8] = include_bytes!("../data/places.tsv.gz");
/// Raise when the data or the rules below change: every photo is then looked up again.
const VERSION: &str = "1";
/// Farther from the nearest known place than this, a name would mislead.
const MAX_KM: f64 = 100.0;
const CITY_KM: f64 = 50.0;
const DISTRICT_KM: f64 = 20.0;

#[derive(Clone, Copy)]
struct Entry<'a> {
    at: [f32; 3],
    country: &'a str,
    state: &'a str,
    city: &'a str,
    district: &'a str,
    latin: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Default)]
pub struct Place {
    pub country: String,
    pub state: String,
    pub city: String,
    pub district: String,
    #[serde(skip)]
    pub latin: String,
}

impl Place {
    fn join(parts: &[&str]) -> String {
        parts
            .iter()
            .copied()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    }
    pub fn path(&self) -> String {
        Self::join(&[&self.country, &self.state, &self.city, &self.district])
    }
    pub fn city_path(&self) -> String {
        Self::join(&[&self.country, &self.state, &self.city])
    }
}

pub struct Places<'a> {
    entries: Vec<Entry<'a>>,
    /// 1 degree cells -> entry numbers.
    cells: HashMap<(i16, i16), Vec<u32>>,
}

fn unpack() -> Result<String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(DATA)
        .read_to_string(&mut text)
        .context("place name data")?;
    Ok(text)
}

fn cell(lat: f64, lon: f64) -> (i16, i16) {
    (lat.floor() as i16, lon.floor() as i16)
}

/// Point on the unit sphere; the straight distance between two of them orders like the real one.
fn unit(lat: f64, lon: f64) -> [f32; 3] {
    let (la, lo) = (lat.to_radians(), lon.to_radians());
    [la.cos() * lo.cos(), la.cos() * lo.sin(), la.sin()].map(|v| v as f32)
}

impl<'a> Places<'a> {
    fn parse(text: &'a str) -> Self {
        let mut entries = Vec::with_capacity(240_000);
        let mut cells: HashMap<_, Vec<u32>> = HashMap::new();
        let (mut country, mut state, mut city) = ("", "", "");
        for line in text.lines() {
            let mut f = line.split('\t');
            let mut next = || f.next().unwrap_or("");
            let (Ok(lat), Ok(lon)) = (next().parse::<f64>(), next().parse::<f64>()) else {
                continue;
            };
            // '' = same as the line before, '-' = none.
            for slot in [&mut country, &mut state, &mut city] {
                match next() {
                    "" => {}
                    "-" => *slot = "",
                    v => *slot = v,
                }
            }
            cells.entry(cell(lat, lon)).or_default().push(entries.len() as u32);
            entries.push(Entry {
                at: unit(lat, lon),
                country,
                state,
                city,
                district: next(),
                latin: next(),
            });
        }
        Self { entries, cells }
    }

    pub fn find(&self, lat: f64, lon: f64) -> Option<Place> {
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) || (lat == 0.0 && lon == 0.0) {
            return None;
        }
        let here = unit(lat, lon);
        let mut best: Option<(f32, &Entry)> = None;
        // A cell is at least 111 km high; its width shrinks towards the poles.
        let (cy, cx) = cell(lat, lon);
        let wide = (1.0 / lat.to_radians().cos().max(0.02)).ceil() as i16;
        for y in cy - 1..=cy + 1 {
            for x in cx - wide..=cx + wide {
                let x = (x + 180).rem_euclid(360) - 180;
                for &i in self.cells.get(&(y, x)).into_iter().flatten() {
                    let e = &self.entries[i as usize];
                    let d: f32 = (0..3).map(|k| (here[k] - e.at[k]).powi(2)).sum();
                    if best.is_none_or(|b| d < b.0) {
                        best = Some((d, e));
                    }
                }
            }
        }
        let (d, e) = best?;
        let d = 2.0 * 6371.0 * (d.sqrt() as f64 / 2.0).min(1.0).asin();
        if d > MAX_KM {
            return None;
        }
        let within = |limit: f64, s: &str| if d <= limit { s.to_string() } else { String::new() };
        Some(Place {
            country: e.country.into(),
            state: e.state.into(),
            city: within(CITY_KM, e.city),
            district: within(DISTRICT_KM, e.district),
            latin: within(CITY_KM, e.latin),
        })
    }
}

fn middle<'a>(at: impl Iterator<Item = &'a [f32; 3]>) -> [f64; 3] {
    // Not divided: only the direction matters.
    at.fold([0.0; 3], |s, p| std::array::from_fn(|k| s[k] + p[k] as f64))
}

/// Where the entries are densest. A Chinese city covers a whole prefecture, and the middle of that
/// is often a mountain far from the city itself.
fn downtown(at: &[[f32; 3]]) -> [f64; 3] {
    const NEAR: f32 = 15.0 / 6371.0;
    let near = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>() < NEAR * NEAR;
    let best = at.iter().max_by_key(|a| at.iter().filter(|b| near(a, b)).count());
    best.map_or([0.0; 3], |a| middle(at.iter().filter(|b| near(a, b))))
}

/// A place to jump to on the map.
#[derive(Debug, Serialize)]
pub struct Hit {
    /// Names from the largest to the smallest, joined with '/'.
    pub path: String,
    /// 0 country .. 3 district
    pub level: usize,
    pub latitude: f64,
    pub longitude: f64,
}

impl Places<'_> {
    /// Places whose name contains the last word, inside places that contain the others
    /// ("杭州 西湖"). Exact names first, then the larger places.
    pub fn search(&self, q: &str, limit: usize) -> Vec<Hit> {
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        let Some((last, rest)) = words.split_last() else {
            return Vec::new();
        };
        // path -> (rank, level, positions of the entries)
        let mut groups: HashMap<String, (usize, usize, Vec<[f32; 3]>)> = HashMap::new();
        for e in &self.entries {
            let names = [e.country, e.state, e.city, e.district].map(str::to_lowercase);
            let latin = e.latin.to_lowercase();
            // The Latin name belongs to the smallest level the entry has.
            let smallest = names.iter().rposition(|n| !n.is_empty()).unwrap_or(0);
            let named =
                |l: usize| (!names[l].is_empty() && names[l].contains(last)) || (l == smallest && latin.contains(last));
            let Some(level) = (0..4).find(|&l| named(l)) else {
                continue;
            };
            if !rest.iter().all(|w| names[..=level].iter().any(|n| n.contains(w))) {
                continue;
            }
            let path = Place::join(&[e.country, e.state, e.city, e.district][..=level]);
            let bare = names[level].trim_end_matches(['市', '区', '县', '省']);
            let exact = names[level] == *last || bare == last || (level == smallest && latin == *last);
            groups
                .entry(path)
                .or_insert_with(|| (if exact { level } else { 4 + level }, level, Vec::new()))
                .2
                .push(e.at);
        }
        let mut hits: Vec<_> = groups.into_iter().collect();
        // Many known places inside: the better known one.
        hits.sort_by(|(pa, a), (pb, b)| (a.0, b.2.len(), pa).cmp(&(b.0, a.2.len(), pb)));
        hits.truncate(limit);
        hits.into_iter()
            .map(|(path, (_, level, at))| {
                let [x, y, z] = if level >= 2 { downtown(&at) } else { middle(at.iter()) };
                Hit {
                    path,
                    level,
                    latitude: z.atan2(x.hypot(y)).to_degrees(),
                    longitude: y.atan2(x).to_degrees(),
                }
            })
            .collect()
    }
}

/// Run `f` with the place data unpacked; it takes about 30 MB, so it is not kept.
pub fn with_places<R>(f: impl FnOnce(&Places) -> Result<R>) -> Result<R> {
    let text = unpack()?;
    f(&Places::parse(&text))
}

impl Library {
    /// Look up the place name of every photo that has coordinates but no name yet.
    pub fn assign_places(&self) -> Result<usize> {
        let mut conn = self.conn()?;
        let known: Option<String> = conn.query_row(
            "SELECT (SELECT value FROM setting WHERE key = 'places_version')",
            [],
            |r| r.get(0),
        )?;
        if known.as_deref() != Some(VERSION) {
            let tx = conn.transaction()?;
            tx.execute("UPDATE asset SET place_id = NULL WHERE place_id IS NOT NULL", [])?;
            tx.execute("DELETE FROM place", [])?;
            tx.execute(
                "INSERT OR REPLACE INTO setting (key, value) VALUES ('places_version', ?1)",
                [VERSION],
            )?;
            tx.commit()?;
        }
        if pending(&conn, 1)?.is_empty() {
            return Ok(0);
        }
        with_places(|places| {
            let mut done = 0;
            loop {
                let batch = pending(&conn, 5000)?;
                if batch.is_empty() {
                    return Ok(done);
                }
                let tx = conn.transaction()?;
                for &(id, lat, lon) in &batch {
                    let place = places.find(lat, lon).unwrap_or_default();
                    let place_id = place_row(&tx, &place)?;
                    // The coordinates may have changed since they were read.
                    tx.prepare_cached(
                        "UPDATE asset SET place_id = ?2 WHERE id = ?1 AND latitude = ?3 AND longitude = ?4",
                    )?
                    .execute(params![id, place_id, lat, lon])?;
                }
                tx.commit()?;
                done += batch.len();
            }
        })
    }
}

fn pending(conn: &Connection, limit: i64) -> Result<Vec<(i64, f64, f64)>> {
    let mut st = conn.prepare_cached(
        "SELECT id, latitude, longitude FROM asset
         WHERE place_id IS NULL AND latitude IS NOT NULL AND longitude IS NOT NULL LIMIT ?1",
    )?;
    let rows = st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn place_row(conn: &Connection, p: &Place) -> Result<i64> {
    let search = [&p.country, &p.state, &p.city, &p.district, &p.latin]
        .map(String::as_str)
        .join(" ");
    // One district can be reached through several Latin names: collect them for searching.
    conn.prepare_cached(
        "INSERT INTO place (path, city_path, country, state, city, district, search) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(path) DO UPDATE SET search = CASE WHEN instr(search, ?8) THEN search ELSE search || ' ' || ?8 END
         RETURNING id",
    )?
    .query_row(
        params![p.path(), p.city_path(), p.country, p.state, p.city, p.district, search.trim(), p.latin],
        |r| r.get(0),
    )
    .map_err(Into::into)
}

/// Name of the place an asset was taken at, for display.
pub fn of_asset(conn: &Connection, asset_id: i64) -> Result<Option<Place>> {
    let mut st = conn.prepare_cached(
        "SELECT p.country, p.state, p.city, p.district FROM asset a JOIN place p ON p.id = a.place_id
         WHERE a.id = ?1 AND p.path != ''",
    )?;
    let mut rows = st.query([asset_id])?;
    Ok(match rows.next()? {
        Some(r) => Some(Place {
            country: r.get(0)?,
            state: r.get(1)?,
            city: r.get(2)?,
            district: r.get(3)?,
            latin: String::new(),
        }),
        None => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_places() {
        with_places(|p| {
            let at = |lat, lon| p.find(lat, lon).map(|x| x.path()).unwrap_or_default();
            assert_eq!(at(30.2467, 120.1485), "中国/浙江省/杭州市/西湖区");
            assert_eq!(at(31.385, 120.98), "中国/江苏省/苏州市/昆山市");
            assert_eq!(at(39.9163, 116.3972), "中国/北京市/东城区");
            assert_eq!(at(48.8584, 2.2945), "法国/巴黎/Paris 16 Passy");
            assert!(at(35.0116, 135.7681).starts_with("日本/京都府/京都"));
            // Middle of the Pacific, missing fix, nonsense.
            assert_eq!(at(0.0, -150.0), "");
            assert_eq!(at(0.0, 0.0), "");
            assert_eq!(at(95.0, 10.0), "");
            // Both sides of the date line see the same Fijian islands.
            assert!(at(-16.8, 179.99).starts_with("斐济") && at(-16.8, -179.99).starts_with("斐济"));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn search_by_name() {
        with_places(|p| {
            let first = |q: &str| p.search(q, 5).into_iter().next().unwrap();
            let h = first("杭州");
            assert_eq!((h.path.as_str(), h.level), ("中国/浙江省/杭州市", 2));
            assert!(
                (h.latitude - 30.27).abs() < 0.12 && (h.longitude - 120.16).abs() < 0.15,
                "{h:?}"
            );
            assert_eq!(first("杭州 西湖").path, "中国/浙江省/杭州市/西湖区");
            assert!(first("Kyoto").path.starts_with("日本/京都府"));
            assert_eq!(first("日本").path, "日本");
            assert!(p.search("  ", 5).is_empty() && p.search("没有这个地方", 5).is_empty());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn names_follow_the_coordinates() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        let c = lib.conn().unwrap();
        c.execute_batch(
            "INSERT INTO asset (id, kind, latitude, longitude, created_at, updated_at) VALUES
               (1, 'photo', 30.2467, 120.1485, '', ''), (2, 'photo', NULL, NULL, '', ''), (3, 'photo', 0, -150, '', '')",
        )
        .unwrap();
        assert_eq!(lib.assign_places().unwrap(), 2);
        assert_eq!(
            lib.assign_places().unwrap(),
            0,
            "a photo far from everything is not looked up again"
        );
        assert_eq!(of_asset(&c, 1).unwrap().unwrap().city, "杭州市");
        assert!(of_asset(&c, 2).unwrap().is_none() && of_asset(&c, 3).unwrap().is_none());
        // Written with the same position (rescan): kept. Moved: looked up again.
        c.execute(
            "UPDATE asset SET latitude = 30.2467, longitude = 120.1485 WHERE id = 1",
            [],
        )
        .unwrap();
        assert!(of_asset(&c, 1).unwrap().is_some());
        c.execute(
            "UPDATE asset SET latitude = 39.9163, longitude = 116.3972 WHERE id = 1",
            [],
        )
        .unwrap();
        assert!(of_asset(&c, 1).unwrap().is_none());
        assert_eq!(lib.assign_places().unwrap(), 1);
        assert_eq!(of_asset(&c, 1).unwrap().unwrap().city, "北京市");
    }
}
