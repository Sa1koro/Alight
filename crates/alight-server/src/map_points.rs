//! Project and group filtered photo locations in the coordinate system of the active map.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use alight_core::query::Filter;
use anyhow::{ensure, Context, Result};
use axum::extract::{Query, State};
use axum::Json;
use rusqlite::{types::Value as Sql, Connection};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{blocking, map::wgs_to_gcj, ApiResult, AppState};

const CLIENT_LIMIT: usize = 20_000;

#[derive(Deserialize, Default)]
pub struct PointParams {
    #[serde(flatten)]
    filter: Filter,
    coord: Option<String>,
    overview: Option<String>,
    view: Option<String>,
    zoom: Option<String>,
    cell: Option<String>,
}

#[derive(Clone, Copy)]
struct Bounds {
    west: f64,
    south: f64,
    east: f64,
    north: f64,
}

impl Bounds {
    fn parse(text: &str) -> Result<Self> {
        let values = text
            .split(',')
            .map(|v| v.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()?;
        let [west, south, east, north] = values[..] else {
            anyhow::bail!("地图范围无效")
        };
        ensure!(values.iter().all(|n| n.is_finite()) && south <= north, "地图范围无效");
        // MapLibre can return an unwrapped interval such as [170, 190] or several world copies.
        let wrap = |lon: f64| {
            if (-180.0..=180.0).contains(&lon) {
                lon
            } else {
                (lon + 180.0).rem_euclid(360.0) - 180.0
            }
        };
        let (west, east) = if (east - west).abs() >= 360.0 {
            (-180.0, 180.0)
        } else {
            (wrap(west), wrap(east))
        };
        Ok(Self {
            west,
            south,
            east,
            north,
        })
    }

    fn contains(self, lat: f64, lon: f64) -> bool {
        (self.south..=self.north).contains(&lat) && in_columns(lon, self.west, self.east)
    }

    /// Narrow the SQLite index scan in WGS-84. Test exact membership only after projecting.
    fn restrict(self, sql: &mut String, params: &mut Vec<Sql>, gcj: bool) {
        let margin = if gcj { 0.02 } else { 1e-9 };
        sql.push_str(" AND a.latitude BETWEEN ? AND ?");
        params.extend([Sql::Real(self.south - margin), Sql::Real(self.north + margin)]);
        sql.push_str(if self.west <= self.east {
            " AND a.longitude BETWEEN ? AND ?"
        } else {
            " AND (a.longitude >= ? OR a.longitude <= ?)"
        });
        params.extend([Sql::Real(self.west - margin), Sql::Real(self.east + margin)]);
    }
}

fn in_columns<T: PartialOrd>(x: T, west: T, east: T) -> bool {
    if west <= east {
        west <= x && x <= east
    } else {
        x >= west || x <= east
    }
}

/// A whole number of ~80 pixel cells spans a 512 * 2^zoom pixel world. Anchoring
/// the grid at the world origin keeps cell IDs and membership stable while panning.
struct Grid {
    zoom: u8,
    side: u32,
}

impl Grid {
    fn new(z: &str) -> Result<Self> {
        let z: f64 = z.parse()?;
        ensure!((0.0..=24.0).contains(&z), "地图缩放级别无效");
        let zoom = z.floor() as u8;
        let side = (512.0 * (1u32 << zoom) as f64 / 80.0).round() as u32;
        Ok(Self { zoom, side })
    }

    fn cell(&self, lat: f64, lon: f64) -> (u32, u32) {
        let index = |value: f64| ((value * self.side as f64) as u32).min(self.side - 1);
        let phi = lat.clamp(-85.05112878, 85.05112878).to_radians();
        (
            index((lon + 180.0) / 360.0),
            index(0.5 - phi.tan().asinh() / (2.0 * PI)),
        )
    }

    fn extent(&self, x: u32, y: u32) -> Bounds {
        let lon = |i: u32| i as f64 / self.side as f64 * 360.0 - 180.0;
        let lat = |i: u32| {
            ((1.0 - 2.0 * i as f64 / self.side as f64) * PI)
                .sinh()
                .atan()
                .to_degrees()
        };
        Bounds {
            west: lon(x),
            east: lon(x + 1),
            south: if y + 1 == self.side { -90.0 } else { lat(y + 1) },
            north: if y == 0 { 90.0 } else { lat(y) },
        }
    }
}

struct Cells {
    grid: Grid,
    west: u32,
    north: u32,
    east: u32,
    south: u32,
}

impl Cells {
    fn for_view(grid: Grid, view: Bounds) -> Self {
        let (mut west, north) = grid.cell(view.north, view.west);
        let (mut east, south) = grid.cell(view.south, view.east);
        if view.west > view.east && west <= east + 1 {
            (west, east) = (0, grid.side - 1);
        }
        Self {
            grid,
            west,
            north,
            east,
            south,
        }
    }

    fn single(text: &str) -> Result<Self> {
        let mut parts = text.split(':');
        let grid = Grid::new(parts.next().context("地图网格无效")?)?;
        let x = parts.next().context("地图网格无效")?.parse::<u32>()?;
        let y = parts.next().context("地图网格无效")?.parse::<u32>()?;
        ensure!(parts.next().is_none() && x < grid.side && y < grid.side, "地图网格无效");
        Ok(Self {
            grid,
            west: x,
            east: x,
            north: y,
            south: y,
        })
    }

    fn extent(&self) -> Bounds {
        let nw = self.grid.extent(self.west, self.north);
        let se = self.grid.extent(self.east, self.south);
        Bounds {
            west: nw.west,
            north: nw.north,
            east: se.east,
            south: se.south,
        }
    }
}

#[derive(Default)]
struct Cluster {
    cover: i64,
    lat_sum: f64,
    lon_sum: f64,
    count: usize,
}

fn query_points(c: &Connection, q: PointParams) -> Result<Value> {
    let gcj = q.coord.as_deref() == Some("gcj02");
    let overview = matches!(q.overview.as_deref(), Some("1" | "true"));
    let view = q.view.as_deref().map(Bounds::parse).transpose()?;
    let cells = match (&q.cell, &q.zoom) {
        (Some(cell), None) if view.is_none() => Some(Cells::single(cell)?),
        (None, Some(zoom)) => Some(Cells::for_view(Grid::new(zoom)?, view.context("缺少地图范围")?)),
        (None, None) => None,
        _ => anyhow::bail!("地图查询范围冲突"),
    };
    let (mut conditions, mut params) = q.filter.sql();
    if let Some(area) = cells.as_ref().map(Cells::extent).or(view) {
        area.restrict(&mut conditions, &mut params, gcj);
    }
    // SQLite can pick the last BETWEEN constraint for the asset_geo index. Keep the
    // narrow viewport after the validity checks to avoid scanning the whole globe.
    let mut stmt = c.prepare(&format!(
        "SELECT a.id, a.latitude, a.longitude FROM asset a
         WHERE a.latitude BETWEEN -90 AND 90 AND a.longitude BETWEEN -180 AND 180 AND {conditions}"
    ))?;
    let mut rows = stmt.query(rusqlite::params_from_iter(params))?;
    let mut points = Vec::new();
    let mut ids = Vec::new();
    let mut groups = BTreeMap::<(u32, u32), Cluster>::new();
    let mut bounds = None;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let (id, lat, lon): (i64, f64, f64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let (lat, lon) = if gcj { wgs_to_gcj(lat, lon) } else { (lat, lon) };
        if let Some(range) = &cells {
            let (x, y) = range.grid.cell(lat, lon);
            if !in_columns(x, range.west, range.east) || !(range.north..=range.south).contains(&y) {
                continue;
            }
            if q.cell.is_some() {
                ids.push(id);
            } else {
                let g = groups.entry((x, y)).or_default();
                g.count += 1;
                g.cover = g.cover.max(id);
                g.lat_sum += lat;
                g.lon_sum += lon;
            }
        } else if let Some(area) = view {
            if area.contains(lat, lon) {
                ids.push(id);
            }
        } else {
            count += 1;
            if !overview || count <= CLIENT_LIMIT {
                points.push((id, lat, lon));
            }
            let [w, s, e, n] = bounds.get_or_insert([lon, lat, lon, lat]);
            *w = w.min(lon);
            *s = s.min(lat);
            *e = e.max(lon);
            *n = n.max(lat);
        }
    }
    if q.cell.is_some() || (view.is_some() && cells.is_none()) {
        ids.sort_unstable();
        return Ok(json!(ids));
    }
    if let Some(range) = cells {
        let zoom = range.grid.zoom;
        return Ok(Value::Array(
            groups
                .into_iter()
                .map(|((x, y), g)| {
                    json!({
                        "cover": g.cover, "count": g.count, "cell": format!("{zoom}:{x}:{y}"),
                        "lat": g.lat_sum / g.count as f64, "lon": g.lon_sum / g.count as f64,
                    })
                })
                .collect(),
        ));
    }
    if !overview || count <= CLIENT_LIMIT {
        points.sort_unstable_by_key(|p| p.0);
    }
    if overview {
        Ok(json!({"count":count, "bounds":bounds, "points":(count <= CLIENT_LIMIT).then_some(points)}))
    } else {
        Ok(json!(points))
    }
}

pub async fn map_points(State(lib): State<AppState>, Query(q): Query<PointParams>) -> ApiResult<Json<Value>> {
    Ok(Json(blocking(move || query_points(&lib.conn()?, q)).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE asset (id INTEGER PRIMARY KEY, latitude REAL, longitude REAL, hidden INTEGER DEFAULT 0, favorite INTEGER DEFAULT 0);
             CREATE TABLE file (asset_id INTEGER PRIMARY KEY, state TEXT DEFAULT 'present');
             CREATE TRIGGER link AFTER INSERT ON asset BEGIN INSERT INTO file(asset_id) VALUES(new.id); END;",
        ).unwrap();
        c
    }

    fn fetch(c: &Connection, query: &str) -> Result<Value> {
        let uri = format!("/api/map/points?{query}").parse()?;
        let Query(q) = Query::<PointParams>::try_from_uri(&uri)?;
        query_points(c, q)
    }

    #[test]
    fn overview_has_a_bounded_point_list_and_keeps_the_legacy_api() {
        let c = fixture();
        assert_eq!(
            fetch(&c, "overview=1").unwrap(),
            json!({"count":0,"bounds":null,"points":[]})
        );
        c.execute_batch(
            "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i < 20000)
             INSERT INTO asset (id, latitude, longitude) SELECT i, 10.0, 2.0 FROM ids;",
        )
        .unwrap();
        let small = fetch(&c, "overview=1").unwrap();
        assert_eq!(small["points"].as_array().unwrap().len(), CLIENT_LIMIT);
        c.execute_batch("INSERT INTO asset(id, latitude, longitude, favorite) VALUES (20001, 20, -8, 1);")
            .unwrap();
        let large = fetch(&c, "overview=1").unwrap();
        assert_eq!(
            large,
            json!({"count":20001,"bounds":[-8.0,10.0,2.0,20.0],"points":null})
        );
        assert_eq!(fetch(&c, "favorite=1").unwrap(), json!([[20001, 20.0, -8.0]]));
    }

    #[test]
    fn view_and_cells_handle_world_wrap_and_always_apply_the_filter() {
        let c = fixture();
        c.execute_batch(
            "INSERT INTO asset VALUES (1,1,179,0,1), (2,1,-179,0,1), (3,1,0,0,1), (4,1,178.9,0,1),
               (5,1,179,0,0), (6,1,179,1,1), (7,1,179,0,1);
             UPDATE file SET state = 'missing' WHERE asset_id = 7;",
        )
        .unwrap();
        let q = "view=178.99,0,-178.99,2&favorite=1";
        assert_eq!(fetch(&c, q).unwrap(), json!([1, 2]));
        assert_eq!(fetch(&c, "view=178.99,0,181.01,2&favorite=1").unwrap(), json!([1, 2]));
        let clusters = fetch(&c, &format!("{q}&zoom=3")).unwrap();
        assert_eq!(clusters.as_array().unwrap().len(), 2);
        // The edge cell includes id 4 just outside the exact viewport.
        let edge = &clusters[1];
        assert_eq!(edge["cover"], 4);
        assert_eq!(edge["count"], 2);
        let cell = edge["cell"].as_str().unwrap();
        assert_eq!(fetch(&c, &format!("cell={cell}&favorite=1")).unwrap(), json!([1, 4]));
        assert_eq!(fetch(&c, &format!("cell={cell}")).unwrap(), json!([1, 4, 5]));
        assert_eq!(
            fetch(&c, "view=-540,-90,540,90&favorite=1").unwrap(),
            json!([1, 2, 3, 4])
        );
    }

    #[test]
    fn shifted_cells_and_precise_selection_use_map_coordinates() {
        let c = fixture();
        c.execute_batch("INSERT INTO asset VALUES (12,39.9073,116.3912,0,0), (13,39.9073,116.3932,0,0);")
            .unwrap();
        let (lat, lon) = wgs_to_gcj(39.9073, 116.3912);
        let view = format!(
            "view={},{},{},{}",
            lon - 0.00001,
            lat - 0.00001,
            lon + 0.00001,
            lat + 0.00001
        );
        assert_eq!(fetch(&c, &view).unwrap(), json!([]));
        assert_eq!(fetch(&c, &format!("{view}&coord=gcj02")).unwrap(), json!([12]));
        let clusters = fetch(&c, &format!("{view}&coord=gcj02&zoom=18")).unwrap();
        let cell = clusters[0]["cell"].as_str().unwrap();
        assert_eq!(clusters[0]["lat"], lat);
        assert_eq!(clusters[0]["lon"], lon);
        assert_eq!(fetch(&c, &format!("cell={cell}&coord=gcj02")).unwrap(), json!([12]));
        for bad in ["cell=40:1:1", "cell=3:9999:0", "view=1,2,3", "view=NaN,0,1,2", "zoom=3"] {
            assert!(fetch(&c, bad).is_err());
        }
    }
}
