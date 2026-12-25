-- v7: journal the temporary copy of a cross-drive move (its name before it is created, its
-- disk file ID right after), so the copy left by an interrupted attempt can be removed.
ALTER TABLE operation_item ADD COLUMN partial_rel TEXT;
ALTER TABLE operation_item ADD COLUMN partial_id TEXT
