-- v11: what local AI models found in pictures (smart.rs). Everything can be computed again, except
-- the names of people and which faces the user assigned by hand.
CREATE TABLE smart_state (
  asset_id INTEGER NOT NULL REFERENCES asset(id) ON DELETE CASCADE,
  task TEXT NOT NULL,
  -- Model and picture the result belongs to; another value means "do it again".
  version TEXT NOT NULL,
  error TEXT,
  PRIMARY KEY (asset_id, task)
) WITHOUT ROWID;
CREATE TABLE smart_clip (
  asset_id INTEGER PRIMARY KEY REFERENCES asset(id) ON DELETE CASCADE,
  vector BLOB NOT NULL
);
CREATE TABLE smart_text (
  asset_id INTEGER PRIMARY KEY REFERENCES asset(id) ON DELETE CASCADE,
  text TEXT NOT NULL,
  -- [{"text", "box": [x, y] * 4 as fractions of the picture}]
  lines TEXT NOT NULL
);
CREATE TABLE person (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL DEFAULT '',
  hidden INTEGER NOT NULL DEFAULT 0,
  cover_face INTEGER,
  created_at TEXT NOT NULL
);
CREATE TABLE smart_face (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  asset_id INTEGER NOT NULL REFERENCES asset(id) ON DELETE CASCADE,
  person_id INTEGER REFERENCES person(id) ON DELETE SET NULL,
  -- Decided by the user: grouping leaves it alone, also when it belongs to nobody.
  fixed INTEGER NOT NULL DEFAULT 0,
  x0 REAL NOT NULL, y0 REAL NOT NULL, x1 REAL NOT NULL, y1 REAL NOT NULL,
  score REAL NOT NULL,
  vector BLOB NOT NULL
);
CREATE INDEX smart_face_asset ON smart_face(asset_id);
CREATE INDEX smart_face_person ON smart_face(person_id, asset_id)
