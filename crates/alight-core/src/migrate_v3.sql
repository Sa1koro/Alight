-- v3: cloud placeholders, on-demand display metadata, filter columns.

-- 1 = OneDrive/cloud placeholder whose content is not on this disk. Reading it would trigger a download,
-- so metadata, thumbnails and hashing skip it.
ALTER TABLE file ADD COLUMN cloud INTEGER NOT NULL DEFAULT 0;

-- Full grouped metadata is now read on demand when a photo is opened, so `json` may be NULL.
CREATE TABLE metadata_raw_v3 (
    file_id   INTEGER PRIMARY KEY REFERENCES file(id) ON DELETE CASCADE,
    source    TEXT NOT NULL,
    json      TEXT,
    num_json  TEXT NOT NULL
);
INSERT INTO metadata_raw_v3 (file_id, source, json, num_json) SELECT file_id, source, json, num_json FROM metadata_raw;
DROP TABLE metadata_raw;
ALTER TABLE metadata_raw_v3 RENAME TO metadata_raw;

ALTER TABLE asset ADD COLUMN iso INTEGER;
ALTER TABLE asset ADD COLUMN f_number REAL;
ALTER TABLE asset ADD COLUMN exposure_s REAL;
ALTER TABLE asset ADD COLUMN focal_mm REAL;
ALTER TABLE asset ADD COLUMN focal_35mm REAL;
ALTER TABLE asset ADD COLUMN ext TEXT;          -- extension of the primary file, for type filters
ALTER TABLE asset ADD COLUMN dir_rel TEXT;      -- folder of the primary file, for folder view
ALTER TABLE asset ADD COLUMN volume_id INTEGER;

CREATE INDEX IF NOT EXISTS asset_model ON asset(model);
CREATE INDEX IF NOT EXISTS asset_lens ON asset(lens);
CREATE INDEX IF NOT EXISTS asset_dir ON asset(volume_id, dir_rel);
CREATE INDEX IF NOT EXISTS file_dir ON file(volume_id, dir_rel);
CREATE INDEX IF NOT EXISTS file_meta ON file(meta_status);

-- Re-derive the new asset columns on the next scan.
UPDATE file SET meta_status = 'pending' WHERE meta_status = 'ok';
