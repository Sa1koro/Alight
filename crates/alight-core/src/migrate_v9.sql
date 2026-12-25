-- v9: capture time and place corrected by the user. Media files stay as they are: the correction
-- lives here and wins over what the file says. The file's own values are kept next to it, up to
-- date, so a correction can be shown as such and taken back without reading the file again.
CREATE TABLE asset_edit (
    asset_id        INTEGER PRIMARY KEY REFERENCES asset(id) ON DELETE CASCADE,
    taken_utc       TEXT,                       -- NULL: time not corrected
    taken_local     TEXT,
    located         INTEGER NOT NULL DEFAULT 0, -- 1: position corrected; without coordinates = removed
    latitude        REAL,
    longitude       REAL,
    file_utc        TEXT,
    file_local      TEXT,
    file_offset_min INTEGER,
    file_source     TEXT,
    file_confidence INTEGER NOT NULL DEFAULT 0,
    file_latitude   REAL,
    file_longitude  REAL,
    file_altitude   REAL
)
