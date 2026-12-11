-- v2: journaled file operations. The v1 operation tables were never written to.
DROP TABLE IF EXISTS operation_item;
DROP TABLE IF EXISTS operation;

CREATE TABLE operation (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL,              -- quarantine | move | undo
    status      TEXT NOT NULL,              -- planned | running | done | partial | failed | undone | discarded
    undo_of     INTEGER REFERENCES operation(id),
    note        TEXT,
    created_at  TEXT NOT NULL,
    finished_at TEXT
);

-- One row per file. Paths are volume-relative so a drive letter change does not break undo.
CREATE TABLE operation_item (
    id            INTEGER PRIMARY KEY,
    operation_id  INTEGER NOT NULL REFERENCES operation(id) ON DELETE CASCADE,
    seq           INTEGER NOT NULL,
    file_id       INTEGER REFERENCES file(id) ON DELETE SET NULL,
    volume_id     INTEGER NOT NULL REFERENCES volume(id),
    src_rel       TEXT NOT NULL,
    dst_rel       TEXT NOT NULL,
    size          INTEGER NOT NULL,
    mtime         TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'planned', -- planned | in_progress | done | skipped | failed | undone
    error         TEXT
);
CREATE INDEX operation_item_op ON operation_item(operation_id, seq);
