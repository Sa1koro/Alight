-- v6: remember why a thumbnail could not be made, and give earlier failures another try:
-- iPhone HEIC files failed with every recent FFmpeg before this version.
ALTER TABLE asset ADD COLUMN thumb_error TEXT;
UPDATE asset SET thumb_status = 'pending' WHERE thumb_status = 'failed';
INSERT OR REPLACE INTO setting (key, value) VALUES ('thumb_retry', '1');
