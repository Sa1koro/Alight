-- v5: find files moved outside Alight by their file ID; cross-volume moves.
CREATE INDEX IF NOT EXISTS file_fileid ON file(volume_id, file_id);

-- Cross-volume moves copy, verify, then set the original aside (never delete).
--   rename: (volume_id, src_rel) -> (volume_id, dst_rel)
--   copy:   (volume_id, src_rel) copied to (dst_volume_id, dst_rel), then the original renamed to (volume_id, aside_rel)
--   uncopy: undo of copy. (volume_id, src_rel) = set-aside original, renamed back to (volume_id, dst_rel);
--           the copy (dst_volume_id, aside_rel) is renamed to (dst_volume_id, aside_dst_rel)
ALTER TABLE operation_item ADD COLUMN action TEXT NOT NULL DEFAULT 'rename';
ALTER TABLE operation_item ADD COLUMN dst_volume_id INTEGER REFERENCES volume(id);
ALTER TABLE operation_item ADD COLUMN aside_rel TEXT;
ALTER TABLE operation_item ADD COLUMN aside_dst_rel TEXT;
ALTER TABLE operation_item ADD COLUMN hash TEXT;
