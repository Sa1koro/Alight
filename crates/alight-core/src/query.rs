//! Asset filters shared by the timeline, map, folder view and facet counts.
//!
//! Every filter becomes a SQL condition over `asset a` plus bound parameters; nothing is spliced
//! into SQL from user input.

use std::collections::BTreeMap;

use anyhow::Result;
use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// Multi-value fields use `|` between values ("Canon EOS R5|iPhone 13").
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Filter {
    /// photo | video | live | pano360 | audio | other
    pub kind: Option<String>,
    /// Camera model as stored (EXIF Model).
    pub model: Option<String>,
    pub lens: Option<String>,
    /// Primary file extension, lower case.
    pub ext: Option<String>,
    /// Local capture date bounds, inclusive, `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
    pub from: Option<String>,
    pub to: Option<String>,
    /// "yes" = has GPS, "no" = no GPS.
    pub gps: Option<String>,
    /// "exact" = date from EXIF/QuickTime/sidecar, "guess" = from file name or modification time.
    pub date: Option<String>,
    /// Folder as `<volume id>:<dir relative to the volume>`; includes subfolders unless `sub` is false.
    pub dir: Option<String>,
    /// "0" / "false" = only this folder. Strings because query strings arrive as text.
    pub sub: Option<String>,
    /// Words that must all occur in the path, notes, camera, place name, tags, albums, names of
    /// people or the text in the picture.
    pub q: Option<String>,
    pub favorite: Option<String>,
    /// Bounding box `west,south,east,north` in degrees.
    pub bbox: Option<String>,
    /// Place paths at any level ("日本", "中国/浙江省/杭州市"); `(none)` = no known place.
    pub place: Option<String>,
    /// Tag ids; an asset matches if it has any of them. `(none)` = untagged.
    pub tag: Option<String>,
    /// Album (collection) id.
    pub album: Option<String>,
    /// Minimum star rating 1..5.
    pub rating: Option<String>,
    /// "only" = the hidden assets, which every other view leaves out.
    pub hidden: Option<String>,
    /// People (ids) who are all in the picture.
    pub person: Option<String>,
    /// Day the asset came into the library, on this computer's calendar: `YYYY-MM-DD`.
    pub added: Option<String>,
}

pub const VISIBLE: &str =
    "a.hidden = 0 AND EXISTS (SELECT 1 FROM file f WHERE f.asset_id = a.id AND f.state = 'present')";

fn truthy(s: &Option<String>) -> Option<bool> {
    s.as_deref().map(|v| !matches!(v, "0" | "false" | "no" | ""))
}

fn values(s: &Option<String>) -> Vec<String> {
    s.as_deref()
        .unwrap_or("")
        .split('|')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(String::from)
        .collect()
}

/// Escape LIKE wildcards; used with `ESCAPE '\'`.
fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// Upper bound for a "YYYY", "YYYY-MM" or "YYYY-MM-DD" prefix so that `<` covers the whole period.
fn date_end(s: &str) -> String {
    format!("{s}\u{ffff}")
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.sql().0 == VISIBLE
    }

    /// WHERE clause (always starts with the visibility rule) and its parameters.
    pub fn sql(&self) -> (String, Vec<Sql>) {
        let mut w = vec![match self.hidden.as_deref() {
            Some("only") => VISIBLE.replacen("a.hidden = 0", "a.hidden = 1", 1),
            _ => VISIBLE.to_string(),
        }];
        let mut p: Vec<Sql> = Vec::new();
        let in_list = |w: &mut Vec<String>, p: &mut Vec<Sql>, col: &str, vals: Vec<String>, none_label: &str| {
            if vals.is_empty() {
                return;
            }
            let mut parts = Vec::new();
            let real: Vec<String> = vals.iter().filter(|v| *v != none_label).cloned().collect();
            if !real.is_empty() {
                parts.push(format!("{col} IN ({})", vec!["?"; real.len()].join(",")));
                p.extend(real.into_iter().map(Sql::Text));
            }
            if vals.iter().any(|v| v == none_label) {
                parts.push(format!("{col} IS NULL"));
            }
            w.push(format!("({})", parts.join(" OR ")));
        };
        in_list(&mut w, &mut p, "a.kind", values(&self.kind), "\u{0}");
        in_list(&mut w, &mut p, "a.model", values(&self.model), NONE);
        in_list(&mut w, &mut p, "a.lens", values(&self.lens), NONE);
        in_list(&mut w, &mut p, "a.ext", values(&self.ext), NONE);
        if let Some(f) = self.from.as_deref().filter(|s| !s.is_empty()) {
            w.push("a.taken_at_local >= ?".into());
            p.push(Sql::Text(f.to_string()));
        }
        if let Some(t) = self.to.as_deref().filter(|s| !s.is_empty()) {
            w.push("a.taken_at_local < ?".into());
            p.push(Sql::Text(date_end(t)));
        }
        if let Some(d) = self.added.as_deref().filter(|s| !s.is_empty()) {
            // Bounds in UTC, so the index on created_at is used.
            w.push(
                "a.created_at >= strftime('%Y-%m-%dT%H:%M:%SZ', ?, 'utc')
                 AND a.created_at < strftime('%Y-%m-%dT%H:%M:%SZ', ?, '+1 day', 'utc')"
                    .into(),
            );
            p.extend([Sql::Text(d.to_string()), Sql::Text(d.to_string())]);
        }
        match self.gps.as_deref() {
            Some("yes") => w.push("a.latitude IS NOT NULL".into()),
            Some("no") => w.push("a.latitude IS NULL".into()),
            _ => {}
        }
        match self.date.as_deref() {
            Some("exact") => w.push("a.date_source NOT IN ('filename', 'mtime')".into()),
            Some("guess") => w.push("(a.date_source IN ('filename', 'mtime') OR a.date_source IS NULL)".into()),
            _ => {}
        }
        if let Some((vid, dir)) = self.dir.as_deref().and_then(|d| d.split_once(':')) {
            if let Ok(vid) = vid.parse::<i64>() {
                w.push("a.volume_id = ?".into());
                p.push(Sql::Integer(vid));
                let dir = dir.trim_matches('/');
                if truthy(&self.sub) == Some(false) {
                    w.push("a.dir_rel = ?".into());
                    p.push(Sql::Text(dir.to_string()));
                } else if !dir.is_empty() {
                    // '0' sorts right after '/', so this range is exactly "dir/..." and uses the index.
                    w.push("(a.dir_rel = ? OR (a.dir_rel >= ? AND a.dir_rel < ?))".into());
                    p.push(Sql::Text(dir.to_string()));
                    p.push(Sql::Text(format!("{dir}/")));
                    p.push(Sql::Text(format!("{dir}0")));
                }
            }
        }
        for word in self.q.as_deref().unwrap_or("").split_whitespace() {
            w.push(
                "(EXISTS (SELECT 1 FROM file fq WHERE fq.asset_id = a.id AND fq.rel_path LIKE ? ESCAPE '\\')
                  OR a.notes LIKE ? ESCAPE '\\' OR a.model LIKE ? ESCAPE '\\'
                  OR a.place_id IN (SELECT id FROM place WHERE search LIKE ? ESCAPE '\\')
                  OR a.id IN (SELECT xq.asset_id FROM asset_tag xq JOIN tag tq ON tq.id = xq.tag_id
                              WHERE tq.name LIKE ? ESCAPE '\\')
                  OR a.id IN (SELECT xq.asset_id FROM collection_asset xq JOIN collection cq ON cq.id = xq.collection_id
                              WHERE cq.name LIKE ? ESCAPE '\\')
                  OR a.id IN (SELECT xq.asset_id FROM smart_face xq JOIN person pq ON pq.id = xq.person_id
                              WHERE pq.name LIKE ? ESCAPE '\\')
                  OR a.id IN (SELECT asset_id FROM smart_text WHERE text LIKE ? ESCAPE '\\'))"
                    .into(),
            );
            let like = Sql::Text(format!("%{}%", like_escape(word)));
            p.extend(std::iter::repeat_n(like, 8));
        }
        let places = values(&self.place);
        if !places.is_empty() {
            let mut parts = Vec::new();
            for path in &places {
                if path == NONE {
                    parts.push("a.place_id IS NULL OR a.place_id = (SELECT id FROM place WHERE path = '')".to_string());
                    continue;
                }
                // '0' sorts right after '/': the place itself and everything inside it.
                parts.push("a.place_id IN (SELECT id FROM place WHERE path = ? OR (path >= ? AND path < ?))".into());
                p.push(Sql::Text(path.clone()));
                p.push(Sql::Text(format!("{path}/")));
                p.push(Sql::Text(format!("{path}0")));
            }
            w.push(format!("({})", parts.join(" OR ")));
        }
        if truthy(&self.favorite) == Some(true) {
            w.push("a.favorite = 1".into());
        }
        let tags = values(&self.tag);
        if !tags.is_empty() {
            let ids: Vec<i64> = tags.iter().filter_map(|t| t.parse().ok()).collect();
            let mut parts = Vec::new();
            if !ids.is_empty() {
                parts.push(format!(
                    "EXISTS (SELECT 1 FROM asset_tag xt WHERE xt.asset_id = a.id AND xt.tag_id IN ({}))",
                    vec!["?"; ids.len()].join(",")
                ));
                p.extend(ids.into_iter().map(Sql::Integer));
            }
            if tags.iter().any(|t| t == NONE) {
                parts.push("NOT EXISTS (SELECT 1 FROM asset_tag xt WHERE xt.asset_id = a.id)".into());
            }
            if !parts.is_empty() {
                w.push(format!("({})", parts.join(" OR ")));
            }
        }
        for id in values(&self.person).iter().filter_map(|p| p.parse::<i64>().ok()) {
            w.push("EXISTS (SELECT 1 FROM smart_face xf WHERE xf.asset_id = a.id AND xf.person_id = ?)".into());
            p.push(Sql::Integer(id));
        }
        if let Some(id) = self.album.as_deref().and_then(|s| s.parse::<i64>().ok()) {
            w.push(
                "EXISTS (SELECT 1 FROM collection_asset xc WHERE xc.asset_id = a.id AND xc.collection_id = ?)".into(),
            );
            p.push(Sql::Integer(id));
        }
        if let Some(r) = self.rating.as_deref().and_then(|s| s.parse::<i64>().ok()) {
            w.push("a.rating >= ?".into());
            p.push(Sql::Integer(r));
        }
        if let Some(b) = &self.bbox {
            let n: Vec<f64> = b.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if let [west, south, east, north] = n[..] {
                w.push("a.latitude BETWEEN ? AND ?".into());
                p.push(Sql::Real(south));
                p.push(Sql::Real(north));
                if west <= east {
                    w.push("a.longitude BETWEEN ? AND ?".into());
                    p.push(Sql::Real(west));
                    p.push(Sql::Real(east));
                } else {
                    // Crosses the antimeridian.
                    w.push("(a.longitude >= ? OR a.longitude <= ?)".into());
                    p.push(Sql::Real(west));
                    p.push(Sql::Real(east));
                }
            }
        }
        (w.join(" AND "), p)
    }
}

/// Value used in multi-value filters and facets for "field not set".
pub const NONE: &str = "(none)";

#[derive(Debug, Serialize)]
pub struct FacetValue {
    pub value: String,
    pub label: String,
    pub count: i64,
}

/// Counts for each filterable field. Each facet is counted with every other filter applied but not
/// its own, so picking one camera still shows how many photos the other cameras have.
pub fn facets(conn: &Connection, f: &Filter) -> Result<BTreeMap<&'static str, Vec<FacetValue>>> {
    let mut out = BTreeMap::new();
    let specs: [(&str, &str, &str, fn(&mut Filter)); 5] = [
        ("kind", "a.kind", "a.kind", |f| f.kind = None),
        ("model", "a.model", "COALESCE(MAX(a.make), '')", |f| f.model = None),
        ("lens", "a.lens", "''", |f| f.lens = None),
        ("ext", "a.ext", "''", |f| f.ext = None),
        ("year", "substr(a.taken_at_local, 1, 4)", "''", |f| {
            f.from = None;
            f.to = None
        }),
    ];
    for (name, col, extra, clear) in specs {
        let mut g = f.clone();
        clear(&mut g);
        let (w, p) = g.sql();
        let sql =
            format!("SELECT {col}, {extra}, COUNT(*) FROM asset a WHERE {w} GROUP BY 1 ORDER BY 3 DESC LIMIT 300");
        let mut st = conn.prepare(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(p), |r| {
            let v: Option<String> = r.get(0)?;
            let extra: Option<String> = r.get(1)?;
            Ok((v, extra.unwrap_or_default(), r.get::<_, i64>(2)?))
        })?;
        let mut list = Vec::new();
        for row in rows {
            let (v, extra, count) = row?;
            let value = v.clone().unwrap_or_else(|| NONE.to_string());
            let label = match (name, v) {
                (_, None) => "未知".to_string(),
                ("model", Some(m)) => camera_label(&extra, &m),
                (_, Some(v)) => v,
            };
            list.push(FacetValue { value, label, count });
        }
        if name == "year" {
            list.sort_by(|a, b| b.value.cmp(&a.value));
        }
        out.insert(name, list);
    }
    {
        let mut g = f.clone();
        g.tag = None;
        let (w, p) = g.sql();
        let mut st = conn.prepare(&format!(
            "SELECT t.id, t.name, COUNT(*) FROM asset a JOIN asset_tag x ON x.asset_id = a.id JOIN tag t ON t.id = x.tag_id
             WHERE {w} GROUP BY t.id ORDER BY 3 DESC LIMIT 500"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(p), |r| {
            Ok(FacetValue {
                value: r.get::<_, i64>(0)?.to_string(),
                label: r.get(1)?,
                count: r.get(2)?,
            })
        })?;
        out.insert("tag", rows.collect::<Result<Vec<_>, _>>()?);
    }
    {
        let mut g = f.clone();
        g.place = None;
        let (w, p) = g.sql();
        for (name, value, label) in [
            ("country", "pl.country", "pl.country"),
            ("city", "pl.city_path", "pl.city"),
        ] {
            let mut st = conn.prepare(&format!(
                "SELECT {value}, {label}, COUNT(*) FROM asset a JOIN place pl ON pl.id = a.place_id
                 WHERE {w} AND {label} != '' GROUP BY 1 ORDER BY 3 DESC LIMIT 500"
            ))?;
            let rows = st.query_map(rusqlite::params_from_iter(p.iter()), |r| {
                Ok(FacetValue {
                    value: r.get(0)?,
                    label: r.get(1)?,
                    count: r.get(2)?,
                })
            })?;
            out.insert(name, rows.collect::<Result<Vec<_>, _>>()?);
        }
    }
    let (w, p) = {
        let mut g = f.clone();
        g.gps = None;
        g.sql()
    };
    let (with, without): (i64, i64) = conn.query_row(
        &format!(
            "SELECT COALESCE(SUM(a.latitude IS NOT NULL), 0), COALESCE(SUM(a.latitude IS NULL), 0) FROM asset a WHERE {w}"
        ),
        rusqlite::params_from_iter(p),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    out.insert(
        "gps",
        vec![
            FacetValue {
                value: "yes".into(),
                label: "有位置".into(),
                count: with,
            },
            FacetValue {
                value: "no".into(),
                label: "无位置".into(),
                count: without,
            },
        ],
    );
    Ok(out)
}

/// "Canon" + "Canon EOS R5" -> "Canon EOS R5"; "Apple" + "iPhone 13" -> "Apple iPhone 13".
pub fn camera_label(make: &str, model: &str) -> String {
    let make = make.trim();
    let first = make.split_whitespace().next().unwrap_or("");
    if make.is_empty() || model.to_lowercase().starts_with(&first.to_lowercase()) {
        model.to_string()
    } else {
        let short = match first.to_uppercase().as_str() {
            "NIKON" => "Nikon",
            "OLYMPUS" => "Olympus",
            "SONY" => "Sony",
            "FUJIFILM" => "Fujifilm",
            "PANASONIC" => "Panasonic",
            _ => first,
        };
        format!("{short} {model}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_filter_is_visibility_only() {
        let (w, p) = Filter::default().sql();
        assert_eq!(w, VISIBLE);
        assert!(p.is_empty());
    }

    #[test]
    fn folder_range_and_lists() {
        let f = Filter {
            model: Some("A|(none)".into()),
            dir: Some("3:photos/2020".into()),
            to: Some("2021-05".into()),
            ..Default::default()
        };
        let (w, p) = f.sql();
        assert!(w.contains("(a.model IN (?) OR a.model IS NULL)"));
        assert!(w.contains("a.dir_rel >= ? AND a.dir_rel < ?"));
        assert_eq!(p.len(), 1 + 1 + 1 + 3);
        assert!(matches!(&p[1], Sql::Text(s) if s.starts_with("2021-05")));
    }

    #[test]
    fn search_words_and_places() {
        let dir = tempfile::tempdir().unwrap();
        let lib = crate::Library::open(dir.path()).unwrap();
        let c = lib.conn().unwrap();
        c.execute_batch(
            "INSERT INTO volume (id, volume_key) VALUES (1, 'v');
             INSERT INTO library_root (id, volume_id, rel_path, added_at) VALUES (1, 1, '', '');
             INSERT INTO asset (id, kind, latitude, longitude, notes, model, created_at, updated_at) VALUES
               (1, 'photo', 30.2467, 120.1485, '和 100% 开心', 'iPhone 13', '', ''),
               (2, 'photo', 35.0116, 135.7681, NULL, 'EOS R5', '', ''),
               (3, 'photo', NULL, NULL, NULL, 'EOS R5', '', '');
             INSERT INTO file (volume_id, root_id, rel_path, dir_rel, name, stem_lower, ext, media_class, size, mtime, asset_id)
               SELECT 1, 1, 'trip/' || id || '.jpg', 'trip', id || '.jpg', id, 'jpg', 'image', 1, '', id FROM asset;
             INSERT INTO tag (id, name) VALUES (1, '家人');
             INSERT INTO asset_tag (asset_id, tag_id) VALUES (3, 1);",
        )
        .unwrap();
        lib.assign_places().unwrap();
        let find = |f: Filter| -> Vec<i64> {
            let (w, p) = f.sql();
            let mut st = c
                .prepare(&format!("SELECT a.id FROM asset a WHERE {w} ORDER BY a.id"))
                .unwrap();
            let rows = st.query_map(rusqlite::params_from_iter(p), |r| r.get(0)).unwrap();
            rows.collect::<Result<_, _>>().unwrap()
        };
        let q = |s: &str| {
            find(Filter {
                q: Some(s.into()),
                ..Default::default()
            })
        };
        assert_eq!(q("杭州"), [1]);
        assert_eq!(q("kyoto"), [2]);
        assert_eq!(q("trip r5"), [2, 3]);
        assert_eq!(q("r5 家人"), [3]);
        assert_eq!(q("100%"), [1]);
        assert_eq!(q("trip 上海"), Vec::<i64>::new());
        let at = |s: &str| {
            find(Filter {
                place: Some(s.into()),
                ..Default::default()
            })
        };
        assert_eq!(at("中国"), [1]);
        assert_eq!(at("中国/浙江省/杭州市|日本"), [1, 2]);
        assert_eq!(at("(none)"), [3]);
        c.execute("UPDATE asset SET hidden = 1 WHERE id = 2", []).unwrap();
        assert_eq!(q("trip"), [1, 3]);
        assert_eq!(
            find(Filter {
                hidden: Some("only".into()),
                ..Default::default()
            }),
            [2]
        );
        c.execute("UPDATE asset SET hidden = 0", []).unwrap();
        let f = facets(
            &c,
            &Filter {
                place: Some("中国".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(f["country"].len(), 2, "the other countries stay selectable");
        assert_eq!(f["model"].len(), 1);
    }

    #[test]
    fn camera_labels() {
        assert_eq!(camera_label("Canon", "Canon EOS R5"), "Canon EOS R5");
        assert_eq!(camera_label("Apple", "iPhone 13"), "Apple iPhone 13");
        assert_eq!(camera_label("NIKON CORPORATION", "D750"), "Nikon D750");
    }
}
