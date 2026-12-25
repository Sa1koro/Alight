//! Photos taken around this day in earlier years.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{Datelike, Duration, NaiveDate};
use serde::Serialize;

use crate::query::VISIBLE;
use crate::Library;

/// Days before and after that are looked at when there is nothing from the day itself.
const NEAR: i64 = 3;

#[derive(Debug, Serialize)]
pub struct Memory {
    pub year: i32,
    /// Everything from then, in the order it was taken.
    pub ids: Vec<i64>,
    /// The one to show for all of them: a favourite or well rated one if there is any.
    pub cover: i64,
}

#[derive(Debug, Serialize)]
pub struct Memories {
    /// Nothing from the day itself: these are from the days around it.
    pub near: bool,
    pub years: Vec<Memory>,
}

fn month_day(d: NaiveDate) -> String {
    d.format("%m-%d").to_string()
}

impl Library {
    /// Only photos that know when they were taken: a file's modification time says little.
    pub fn memories(&self, today: NaiveDate) -> Result<Memories> {
        let mut days = vec![month_day(today)];
        // 29 February has its day in the other years too.
        if days[0] == "02-28" && !today.leap_year() {
            days.push("02-29".into());
        }
        let years = self.taken_on(today, &days)?;
        if !years.is_empty() {
            return Ok(Memories { near: false, years });
        }
        let around: Vec<String> = (-NEAR..=NEAR).map(|n| month_day(today + Duration::days(n))).collect();
        let years = self.taken_on(today, &around)?;
        Ok(Memories {
            near: !years.is_empty(),
            years,
        })
    }

    fn taken_on(&self, today: NaiveDate, days: &[String]) -> Result<Vec<Memory>> {
        let conn = self.conn()?;
        let marks = vec!["?"; days.len()].join(",");
        let mut st = conn.prepare(&format!(
            "SELECT a.id, CAST(substr(a.taken_at_local, 1, 4) AS INTEGER), a.favorite * 10 + a.rating,
                    a.kind IN ('photo', 'live')
             FROM asset a WHERE substr(a.taken_at_local, 6, 5) IN ({marks}) AND a.taken_at_local < ?
               AND a.date_confidence > 0 AND a.kind IN ('photo', 'live', 'video', 'pano360') AND {VISIBLE}
             ORDER BY a.taken_at_local, a.id"
        ))?;
        // Well before last week, also around new year.
        let before = (today - Duration::days(300)).to_string();
        let mut by_year: BTreeMap<i32, Vec<(i64, i64)>> = BTreeMap::new();
        let mut rows = st.query(rusqlite::params_from_iter(days.iter().chain([&before])))?;
        while let Some(r) = rows.next()? {
            let score = r.get::<_, i64>(2)? * 2 + r.get::<_, i64>(3)?;
            by_year.entry(r.get(1)?).or_default().push((r.get(0)?, score));
        }
        Ok(by_year
            .into_iter()
            .rev()
            .filter(|(year, _)| *year < today.year())
            .filter_map(|(year, items)| {
                let best = items.iter().map(|i| i.1).max()?;
                let good: Vec<i64> = items.iter().filter(|i| i.1 == best).map(|i| i.0).collect();
                Some(Memory {
                    year,
                    cover: good[good.len() / 2],
                    ids: items.into_iter().map(|i| i.0).collect(),
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(taken: &[(&str, i64, i64)]) -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        let c = lib.conn().unwrap();
        c.execute_batch(
            "INSERT INTO volume (id, volume_key, online) VALUES (1, 'v', 1);
             INSERT INTO library_root (id, volume_id, rel_path, added_at) VALUES (1, 1, '', '');",
        )
        .unwrap();
        for (i, (day, confidence, favorite)) in taken.iter().enumerate() {
            let id = i as i64 + 1;
            c.execute(
                "INSERT INTO asset (id, kind, volume_id, dir_rel, primary_file_id, taken_at_local, date_confidence, favorite, created_at, updated_at)
                 VALUES (?1, 'photo', 1, '', ?1, ?2 || 'T10:00:00', ?3, ?4, '', '')",
                rusqlite::params![id, day, confidence, favorite],
            )
            .unwrap();
            c.execute(
                "INSERT INTO file (id, volume_id, root_id, rel_path, dir_rel, name, stem_lower, ext, media_class, size, mtime, asset_id, role)
                 VALUES (?1, 1, 1, ?1, '', ?1, ?1, 'jpg', 'image', 1, '', ?1, 'primary')",
                [id],
            )
            .unwrap();
        }
        drop(c);
        (dir, lib)
    }
    fn on(lib: &Library, day: &str) -> (bool, Vec<(i32, Vec<i64>, i64)>) {
        let m = lib.memories(day.parse().unwrap()).unwrap();
        (m.near, m.years.into_iter().map(|y| (y.year, y.ids, y.cover)).collect())
    }

    #[test]
    fn this_day_in_earlier_years() {
        let (_d, lib) = library(&[
            ("2021-06-10", 3, 0),
            ("2021-06-10", 3, 1),
            ("2021-06-10", 3, 0),
            ("2023-06-10", 3, 0),
            ("2022-06-10", 0, 0), // date guessed from the file
            ("2025-06-10", 3, 0), // today
            ("2022-06-12", 3, 0),
        ]);
        assert_eq!(
            on(&lib, "2025-06-10"),
            (false, vec![(2023, vec![4], 4), (2021, vec![1, 2, 3], 2)])
        );
        // Nothing on the day itself: the days around it.
        assert_eq!(on(&lib, "2025-06-13").0, true);
        assert_eq!(on(&lib, "2025-06-13").1.len(), 3);
        assert_eq!(on(&lib, "2025-08-01"), (false, vec![]));
    }

    #[test]
    fn turn_of_the_year_and_leap_day() {
        let (_d, lib) = library(&[("2024-12-31", 3, 0), ("2020-12-30", 3, 0), ("2020-02-29", 3, 0)]);
        // Two days ago is no memory.
        assert_eq!(on(&lib, "2025-01-02"), (true, vec![(2020, vec![2], 2)]));
        assert_eq!(on(&lib, "2025-02-28"), (false, vec![(2020, vec![3], 3)]));
    }
}
