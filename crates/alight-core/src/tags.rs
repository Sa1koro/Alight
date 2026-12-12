//! Tags and albums (collections). Database only: nothing here touches media files.

use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::library::Library;

#[derive(Serialize, Debug, Clone)]
pub struct Tag {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    pub count: i64,
}

#[derive(Serialize, Debug, Clone)]
pub struct Album {
    pub id: i64,
    pub name: String,
    pub count: i64,
    pub cover: Option<i64>,
}

fn clean(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        bail!("名称不能为空");
    }
    if n.chars().count() > 100 {
        bail!("名称太长");
    }
    Ok(n.to_string())
}

/// Find a tag by name (case-insensitive) or create it.
pub fn tag_id(conn: &Connection, name: &str) -> Result<i64> {
    let name = clean(name)?;
    if let Some(id) = conn
        .query_row("SELECT id FROM tag WHERE name = ?1 COLLATE NOCASE", [&name], |r| {
            r.get(0)
        })
        .optional()?
    {
        return Ok(id);
    }
    conn.execute("INSERT INTO tag (name) VALUES (?1)", [&name])?;
    Ok(conn.last_insert_rowid())
}

pub fn album_id(conn: &Connection, name: &str) -> Result<i64> {
    let name = clean(name)?;
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM collection WHERE name = ?1 COLLATE NOCASE AND kind = 'manual'",
            [&name],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    conn.execute("INSERT INTO collection (name) VALUES (?1)", [&name])?;
    Ok(conn.last_insert_rowid())
}

impl Library {
    pub fn tags(&self) -> Result<Vec<Tag>> {
        let c = self.conn()?;
        let mut st = c.prepare(&format!(
            "SELECT t.id, t.name, t.color,
                    (SELECT COUNT(*) FROM asset_tag x JOIN asset a ON a.id = x.asset_id
                      WHERE x.tag_id = t.id AND {})
             FROM tag t ORDER BY t.name COLLATE NOCASE",
            crate::query::VISIBLE
        ))?;
        let rows = st.query_map([], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
                count: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn create_tag(&self, name: &str, color: Option<&str>) -> Result<i64> {
        let c = self.conn()?;
        let id = tag_id(&c, name)?;
        if let Some(col) = color {
            c.execute("UPDATE tag SET color = ?2 WHERE id = ?1", params![id, col])?;
        }
        Ok(id)
    }

    /// Rename or recolour. Renaming onto an existing tag merges the two.
    pub fn update_tag(&self, id: i64, name: Option<&str>, color: Option<&str>) -> Result<i64> {
        let mut c = self.conn()?;
        let tx = c.transaction()?;
        let mut id = id;
        if let Some(name) = name {
            let name = clean(name)?;
            let other: Option<i64> = tx
                .query_row(
                    "SELECT id FROM tag WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                    params![name, id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(other) = other {
                tx.execute(
                    "INSERT OR IGNORE INTO asset_tag (asset_id, tag_id, source, confidence)
                     SELECT asset_id, ?2, source, confidence FROM asset_tag WHERE tag_id = ?1",
                    params![id, other],
                )?;
                tx.execute("DELETE FROM tag WHERE id = ?1", [id])?;
                id = other;
            } else {
                tx.execute("UPDATE tag SET name = ?2 WHERE id = ?1", params![id, name])?;
            }
        }
        if let Some(col) = color {
            let col = (!col.is_empty()).then_some(col);
            tx.execute("UPDATE tag SET color = ?2 WHERE id = ?1", params![id, col])?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn delete_tag(&self, id: i64) -> Result<()> {
        self.conn()?.execute("DELETE FROM tag WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Add tags (by name, created when new) and remove tags (by id) on many assets at once.
    pub fn tag_assets(&self, asset_ids: &[i64], add: &[String], remove: &[i64], source: &str) -> Result<()> {
        let mut c = self.conn()?;
        let tx = c.transaction()?;
        let add_ids: Vec<i64> = add.iter().map(|n| tag_id(&tx, n)).collect::<Result<_>>()?;
        for a in asset_ids {
            for t in &add_ids {
                tx.prepare_cached("INSERT OR IGNORE INTO asset_tag (asset_id, tag_id, source) VALUES (?1, ?2, ?3)")?
                    .execute(params![a, t, source])?;
            }
            for t in remove {
                tx.prepare_cached("DELETE FROM asset_tag WHERE asset_id = ?1 AND tag_id = ?2")?
                    .execute(params![a, t])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn asset_tags(&self, conn: &Connection, asset_id: i64) -> Result<Vec<Tag>> {
        let mut st = conn.prepare(
            "SELECT t.id, t.name, t.color FROM asset_tag x JOIN tag t ON t.id = x.tag_id
             WHERE x.asset_id = ?1 ORDER BY t.name COLLATE NOCASE",
        )?;
        let rows = st.query_map([asset_id], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
                count: 0,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn albums(&self) -> Result<Vec<Album>> {
        let c = self.conn()?;
        let mut st = c.prepare(&format!(
            "SELECT c.id, c.name,
                    (SELECT COUNT(*) FROM collection_asset x JOIN asset a ON a.id = x.asset_id
                      WHERE x.collection_id = c.id AND {v}),
                    (SELECT MAX(a.id) FROM collection_asset x JOIN asset a ON a.id = x.asset_id
                      WHERE x.collection_id = c.id AND {v})
             FROM collection c WHERE c.kind = 'manual' ORDER BY c.name COLLATE NOCASE",
            v = crate::query::VISIBLE
        ))?;
        let rows = st.query_map([], |r| {
            Ok(Album {
                id: r.get(0)?,
                name: r.get(1)?,
                count: r.get(2)?,
                cover: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn create_album(&self, name: &str) -> Result<i64> {
        album_id(&self.conn()?, name)
    }

    pub fn rename_album(&self, id: i64, name: &str) -> Result<()> {
        let name = clean(name)?;
        self.conn()?
            .execute("UPDATE collection SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    pub fn delete_album(&self, id: i64) -> Result<()> {
        self.conn()?.execute("DELETE FROM collection WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn album_assets(&self, album: i64, add: &[i64], remove: &[i64]) -> Result<()> {
        let mut c = self.conn()?;
        let tx = c.transaction()?;
        for a in add {
            tx.prepare_cached("INSERT OR IGNORE INTO collection_asset (collection_id, asset_id) VALUES (?1, ?2)")?
                .execute(params![album, a])?;
        }
        for a in remove {
            tx.prepare_cached("DELETE FROM collection_asset WHERE collection_id = ?1 AND asset_id = ?2")?
                .execute(params![album, a])?;
        }
        tx.commit()?;
        Ok(())
    }
}
