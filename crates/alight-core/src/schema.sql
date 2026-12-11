-- Alight library schema, version 1.
-- Media files are never copied: `file` rows point at files in place on their volume.

CREATE TABLE IF NOT EXISTS volume (
    id            INTEGER PRIMARY KEY,
    volume_key    TEXT NOT NULL UNIQUE,      -- Windows volume GUID path, or mount point elsewhere
    label         TEXT,
    serial        TEXT,
    last_mount    TEXT,                      -- e.g. "E:\" ; changes when the drive letter changes
    online        INTEGER NOT NULL DEFAULT 0,
    last_seen_at  TEXT
);

CREATE TABLE IF NOT EXISTS library_root (
    id         INTEGER PRIMARY KEY,
    volume_id  INTEGER NOT NULL REFERENCES volume(id),
    rel_path   TEXT NOT NULL,                -- relative to the volume mount, '' = whole volume
    excludes   TEXT NOT NULL DEFAULT '[]',   -- JSON array of glob-ish folder names to skip
    added_at   TEXT NOT NULL,
    last_scan_at TEXT,
    UNIQUE (volume_id, rel_path)
);

CREATE TABLE IF NOT EXISTS asset (
    id              INTEGER PRIMARY KEY,
    kind            TEXT NOT NULL,           -- photo | video | live | pano360 | audio | other
    taken_at_utc    TEXT,                    -- ISO 8601 UTC, used for ordering
    taken_at_local  TEXT,                    -- wall-clock time as shot, no offset
    tz_offset_min   INTEGER,                 -- minutes east of UTC when known
    date_source     TEXT,                    -- exif | exif_offset | quicktime | sidecar | filename | mtime
    date_confidence INTEGER NOT NULL DEFAULT 0, -- 0 low .. 3 high
    width           INTEGER,
    height          INTEGER,
    orientation     INTEGER,
    duration_ms     INTEGER,
    latitude        REAL,
    longitude       REAL,
    altitude        REAL,
    make            TEXT,
    model           TEXT,
    lens            TEXT,
    rating          INTEGER NOT NULL DEFAULT 0,
    color_label     TEXT,
    favorite        INTEGER NOT NULL DEFAULT 0,
    hidden          INTEGER NOT NULL DEFAULT 0,
    notes           TEXT,
    primary_file_id INTEGER,
    thumb_path      TEXT,                    -- relative to the library cache dir
    thumb_key       TEXT,                    -- primary file id + size + mtime the thumbnail was made from
    thumb_status    TEXT NOT NULL DEFAULT 'pending', -- pending | ok | failed | unsupported
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS asset_taken ON asset(taken_at_utc);
CREATE INDEX IF NOT EXISTS asset_geo ON asset(latitude, longitude);

CREATE TABLE IF NOT EXISTS file (
    id             INTEGER PRIMARY KEY,
    volume_id      INTEGER NOT NULL REFERENCES volume(id),
    root_id        INTEGER NOT NULL REFERENCES library_root(id),
    rel_path       TEXT NOT NULL,            -- relative to the volume mount, '\' or '/' as on disk
    dir_rel        TEXT NOT NULL,            -- parent folder, same convention
    name           TEXT NOT NULL,
    stem_lower     TEXT NOT NULL,            -- file name without extension, lower case (pairing key)
    ext            TEXT NOT NULL,            -- lower case, no dot
    media_class    TEXT NOT NULL,            -- image | raw | video | insta_photo | insta_video | insta_proxy | sidecar | audio | other
    size           INTEGER NOT NULL,
    mtime          TEXT NOT NULL,
    ctime          TEXT,
    file_id        TEXT,                     -- NTFS file reference number / inode
    quick_hash     TEXT,                     -- xxh3 of size + first and last 64 KiB
    content_hash   TEXT,                     -- blake3 of whole file, computed for duplicate candidates
    asset_id       INTEGER REFERENCES asset(id),
    role           TEXT,                     -- primary | raw | live_video | proxy | sidecar | member
    state          TEXT NOT NULL DEFAULT 'present', -- present | missing | quarantined
    meta_status    TEXT NOT NULL DEFAULT 'pending', -- pending | ok | failed
    seen_scan      INTEGER NOT NULL DEFAULT 0,
    UNIQUE (volume_id, rel_path)
);
CREATE INDEX IF NOT EXISTS file_asset ON file(asset_id);
CREATE INDEX IF NOT EXISTS file_dir_stem ON file(volume_id, dir_rel, stem_lower);
CREATE INDEX IF NOT EXISTS file_size ON file(size);
CREATE INDEX IF NOT EXISTS file_hash ON file(content_hash);

CREATE TABLE IF NOT EXISTS metadata_raw (
    file_id   INTEGER PRIMARY KEY REFERENCES file(id) ON DELETE CASCADE,
    source    TEXT NOT NULL,                 -- exiftool | builtin
    json      TEXT NOT NULL,                 -- full grouped output, for display
    num_json  TEXT NOT NULL                  -- numeric values of the indexed tags
);

CREATE TABLE IF NOT EXISTS tag (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL,
    parent_id INTEGER REFERENCES tag(id),
    color     TEXT,
    UNIQUE (parent_id, name)
);
CREATE TABLE IF NOT EXISTS asset_tag (
    asset_id   INTEGER NOT NULL REFERENCES asset(id) ON DELETE CASCADE,
    tag_id     INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
    source     TEXT NOT NULL DEFAULT 'manual', -- manual | ai
    confidence REAL,
    PRIMARY KEY (asset_id, tag_id)
);

CREATE TABLE IF NOT EXISTS collection (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL,
    parent_id INTEGER REFERENCES collection(id),
    kind      TEXT NOT NULL DEFAULT 'manual', -- manual | smart
    rule_json TEXT
);
CREATE TABLE IF NOT EXISTS collection_asset (
    collection_id INTEGER NOT NULL REFERENCES collection(id) ON DELETE CASCADE,
    asset_id      INTEGER NOT NULL REFERENCES asset(id) ON DELETE CASCADE,
    PRIMARY KEY (collection_id, asset_id)
);

CREATE TABLE IF NOT EXISTS dup_group (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL,                -- exact | near
    key        TEXT NOT NULL UNIQUE,         -- content hash for exact groups
    size       INTEGER,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dup_member (
    group_id       INTEGER NOT NULL REFERENCES dup_group(id) ON DELETE CASCADE,
    file_id        INTEGER NOT NULL REFERENCES file(id) ON DELETE CASCADE,
    suggested_keep INTEGER NOT NULL DEFAULT 0,
    reason         TEXT,
    PRIMARY KEY (group_id, file_id)
);

-- Every change to the user's disks goes through an operation with a journal.
CREATE TABLE IF NOT EXISTS operation (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL,                -- move | quarantine | restore
    status     TEXT NOT NULL,                -- planned | running | done | failed | undone
    plan_json  TEXT NOT NULL,
    created_at TEXT NOT NULL,
    finished_at TEXT
);
CREATE TABLE IF NOT EXISTS operation_item (
    id           INTEGER PRIMARY KEY,
    operation_id INTEGER NOT NULL REFERENCES operation(id) ON DELETE CASCADE,
    file_id      INTEGER REFERENCES file(id),
    src_path     TEXT NOT NULL,
    dst_path     TEXT NOT NULL,
    hash_before  TEXT,
    status       TEXT NOT NULL DEFAULT 'planned', -- planned | done | failed | undone | skipped
    error        TEXT
);

CREATE TABLE IF NOT EXISTS setting (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
