//! Corrections to capture time and position. They live in the library database only: the media
//! files are never written. A correction wins over the file and survives rescans and moves.

use anyhow::{ensure, Result};
use chrono::{Datelike, Duration, NaiveDateTime};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{dates, db::now, places, query::VISIBLE, Library};

const LOCAL: &str = "%Y-%m-%dT%H:%M:%S";
const UTC: &str = "%Y-%m-%dT%H:%M:%SZ";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeEdit {
    /// Wall-clock time where the picture was taken, "2024-05-01T12:30:00".
    Set(String),
    /// The camera clock was wrong: move every photo by this many seconds.
    Shift(i64),
    /// Back to what the file says.
    Reset,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceEdit {
    /// WGS-84.
    Set {
        lat: f64,
        lon: f64,
    },
    Remove,
    Reset,
}

/// Time and position of an asset as stored in `asset`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    pub utc: Option<String>,
    pub local: Option<String>,
    pub offset_min: Option<i32>,
    pub source: Option<String>,
    pub confidence: i64,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub alt: Option<f64>,
}

/// What the file says, for assets with a correction.
#[derive(Debug, Serialize)]
pub struct Edited {
    pub time: bool,
    pub location: bool,
    pub file_taken_local: Option<String>,
    pub file_latitude: Option<f64>,
    pub file_longitude: Option<f64>,
}

/// A photo with a position, taken shortly before or after another one.
#[derive(Debug, Serialize)]
pub struct Neighbour {
    pub asset_id: i64,
    pub latitude: f64,
    pub longitude: f64,
    pub place: Option<places::Place>,
    /// Negative: taken earlier.
    pub minutes: i64,
}

/// Indexing found (new) values in the file: remember them, and return the ones that apply.
pub(crate) fn reconcile(conn: &Connection, asset_id: i64, file: Facts) -> Result<Facts> {
    let edit = conn
        .prepare_cached(
            "UPDATE asset_edit SET file_utc = ?2, file_local = ?3, file_offset_min = ?4, file_source = ?5,
               file_confidence = ?6, file_latitude = ?7, file_longitude = ?8, file_altitude = ?9
             WHERE asset_id = ?1 RETURNING taken_utc, taken_local, located, latitude, longitude",
        )?
        .query_row(
            params![
                asset_id,
                file.utc,
                file.local,
                file.offset_min,
                file.source,
                file.confidence,
                file.lat,
                file.lon,
                file.alt
            ],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, Option<f64>>(3)?,
                    r.get::<_, Option<f64>>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((utc, local, located, lat, lon)) = edit else {
        return Ok(file);
    };
    let mut v = file;
    if local.is_some() {
        v.utc = utc;
        v.local = local;
        v.source = Some("manual".into());
        v.confidence = 3;
    }
    if located {
        v.lat = lat;
        v.lon = lon;
        v.alt = None;
    }
    Ok(v)
}

/// Two assets become one: keep the corrections of both, the survivor's first.
pub(crate) fn merge(conn: &Connection, from: i64, into: i64) -> Result<()> {
    conn.prepare_cached("INSERT OR IGNORE INTO asset_edit (asset_id) SELECT ?2 FROM asset_edit WHERE asset_id = ?1")?
        .execute(params![from, into])?;
    conn.prepare_cached(
        "UPDATE asset_edit AS dst SET
           taken_utc = CASE WHEN dst.taken_local IS NULL THEN src.taken_utc ELSE dst.taken_utc END,
           taken_local = COALESCE(dst.taken_local, src.taken_local),
           latitude = CASE WHEN dst.located THEN dst.latitude ELSE src.latitude END,
           longitude = CASE WHEN dst.located THEN dst.longitude ELSE src.longitude END,
           located = MAX(dst.located, src.located)
         FROM asset_edit AS src WHERE src.asset_id = ?1 AND dst.asset_id = ?2",
    )?
    .execute(params![from, into])?;
    Ok(())
}

pub fn of_asset(conn: &Connection, asset_id: i64) -> Result<Option<Edited>> {
    Ok(conn
        .prepare_cached(
            "SELECT taken_local IS NOT NULL, located, file_local, file_latitude, file_longitude
             FROM asset_edit WHERE asset_id = ?1",
        )?
        .query_row([asset_id], |r| {
            Ok(Edited {
                time: r.get(0)?,
                location: r.get(1)?,
                file_taken_local: r.get(2)?,
                file_latitude: r.get(3)?,
                file_longitude: r.get(4)?,
            })
        })
        .optional()?)
}

impl Library {
    /// Correct time and / or position of these assets. Returns how many were changed; shifting
    /// skips photos without a time.
    pub fn edit_assets(&self, ids: &[i64], time: Option<&TimeEdit>, place: Option<&PlaceEdit>) -> Result<usize> {
        if let Some(PlaceEdit::Set { lat, lon }) = place {
            ensure!(
                (-90.0..=90.0).contains(lat) && (-180.0..=180.0).contains(lon),
                "坐标超出范围：纬度在 -90 到 90 之间，经度在 -180 到 180 之间"
            );
        }
        let fixed = match time {
            Some(TimeEdit::Set(s)) => Some(parse_local(s)?),
            _ => None,
        };
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let mut changed = 0;
        for &id in ids {
            tx.prepare_cached(
                "INSERT OR IGNORE INTO asset_edit (asset_id, file_utc, file_local, file_offset_min, file_source,
                   file_confidence, file_latitude, file_longitude, file_altitude)
                 SELECT id, taken_at_utc, taken_at_local, tz_offset_min, date_source, date_confidence, latitude,
                   longitude, altitude FROM asset WHERE id = ?1",
            )?
            .execute([id])?;
            let mut hit = false;
            match time {
                Some(TimeEdit::Reset) => {
                    hit |= tx
                        .prepare_cached(
                            "UPDATE asset_edit SET taken_utc = NULL, taken_local = NULL
                             WHERE asset_id = ?1 AND taken_local IS NOT NULL",
                        )?
                        .execute([id])?
                        > 0;
                }
                Some(edit) => {
                    let current: Option<(Option<String>, Option<i32>)> = tx
                        .prepare_cached("SELECT taken_at_local, tz_offset_min FROM asset WHERE id = ?1")?
                        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                        .optional()?;
                    if let Some((local, offset)) = current {
                        let target = match edit {
                            TimeEdit::Shift(s) => local
                                .and_then(|l| NaiveDateTime::parse_from_str(&l, LOCAL).ok())
                                .and_then(|l| l.checked_add_signed(Duration::try_seconds(*s)?))
                                .filter(|l| (1000..=9999).contains(&l.year())),
                            _ => fixed,
                        };
                        if let Some(local) = target {
                            let utc = dates::to_utc(local, offset);
                            tx.prepare_cached(
                                "UPDATE asset_edit SET taken_utc = ?2, taken_local = ?3 WHERE asset_id = ?1",
                            )?
                            .execute(params![
                                id,
                                utc.format(UTC).to_string(),
                                local.format(LOCAL).to_string()
                            ])?;
                            hit = true;
                        }
                    }
                }
                None => {}
            }
            if let Some(p) = place {
                let (located, lat, lon) = match *p {
                    PlaceEdit::Set { lat, lon } => (true, Some(lat), Some(lon)),
                    PlaceEdit::Remove => (true, None, None),
                    PlaceEdit::Reset => (false, None, None),
                };
                hit |= tx
                    .prepare_cached(
                        "UPDATE asset_edit SET located = ?2, latitude = ?3, longitude = ?4
                         WHERE asset_id = ?1 AND (located OR ?2)",
                    )?
                    .execute(params![id, located, lat, lon])?
                    > 0;
            }
            if hit {
                tx.prepare_cached(
                    "UPDATE asset SET
                       taken_at_utc = CASE WHEN e.taken_local IS NULL THEN e.file_utc ELSE e.taken_utc END,
                       taken_at_local = COALESCE(e.taken_local, e.file_local),
                       date_source = CASE WHEN e.taken_local IS NULL THEN e.file_source ELSE 'manual' END,
                       date_confidence = CASE WHEN e.taken_local IS NULL THEN e.file_confidence ELSE 3 END,
                       latitude = CASE WHEN e.located THEN e.latitude ELSE e.file_latitude END,
                       longitude = CASE WHEN e.located THEN e.longitude ELSE e.file_longitude END,
                       altitude = CASE WHEN e.located THEN NULL ELSE e.file_altitude END,
                       updated_at = ?2
                     FROM asset_edit e WHERE e.asset_id = asset.id AND asset.id = ?1",
                )?
                .execute(params![id, now()])?;
                changed += 1;
            }
            tx.prepare_cached("DELETE FROM asset_edit WHERE asset_id = ?1 AND taken_local IS NULL AND NOT located")?
                .execute([id])?;
        }
        tx.commit()?;
        drop(conn);
        if changed > 0 && place.is_some() {
            self.assign_places()?;
        }
        Ok(changed)
    }

    /// The nearest photos in time (before and after, within 12 hours) that have a position:
    /// usually the phone's pictures from the same outing.
    pub fn located_around(&self, asset_id: i64) -> Result<Vec<Neighbour>> {
        let conn = self.conn()?;
        let at: Option<String> =
            conn.query_row("SELECT taken_at_utc FROM asset WHERE id = ?1", [asset_id], |r| r.get(0))?;
        let Some(at) = at else {
            return Ok(Vec::new());
        };
        let mut found: Vec<Neighbour> = Vec::new();
        for (cmp, dir) in [("<=", "DESC"), (">", "ASC")] {
            let hit = conn
                .prepare(&format!(
                    "SELECT a.id, a.latitude, a.longitude,
                       CAST(round((julianday(a.taken_at_utc) - julianday(?1)) * 1440) AS INTEGER)
                     FROM asset a WHERE a.taken_at_utc {cmp} ?1 AND a.id != ?2 AND a.latitude IS NOT NULL
                       AND a.longitude IS NOT NULL AND a.date_confidence >= 2 AND {VISIBLE}
                       AND a.taken_at_utc BETWEEN strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '-12 hours')
                                              AND strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '+12 hours')
                     ORDER BY a.taken_at_utc {dir} LIMIT 1"
                ))?
                .query_row(params![at, asset_id], |r| {
                    Ok(Neighbour {
                        asset_id: r.get(0)?,
                        latitude: r.get(1)?,
                        longitude: r.get(2)?,
                        place: None,
                        minutes: r.get(3)?,
                    })
                })
                .optional()?;
            if let Some(mut n) = hit {
                n.place = places::of_asset(&conn, n.asset_id)?;
                // Practically the same spot twice is one suggestion.
                if !found
                    .iter()
                    .any(|f| (f.latitude - n.latitude).abs() < 0.001 && (f.longitude - n.longitude).abs() < 0.001)
                {
                    found.push(n);
                }
            }
        }
        found.sort_by_key(|n| n.minutes.abs());
        Ok(found)
    }
}

fn parse_local(s: &str) -> Result<NaiveDateTime> {
    // Browsers leave the seconds out when they are zero.
    let t = NaiveDateTime::parse_from_str(s, LOCAL)
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M"))
        .map_err(|_| anyhow::anyhow!("看不懂这个时间：{s}"))?;
    ensure!((1000..=9999).contains(&t.year()), "年份要写成四位数");
    Ok(t)
}
