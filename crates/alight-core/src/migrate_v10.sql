-- v10: pictures turned, straightened, mirrored or cropped by the user (JSON, see picture.rs).
-- Applied when thumbnails and previews are made; the files stay as they are.
ALTER TABLE asset ADD COLUMN picture_edit TEXT;
-- "Recently added".
CREATE INDEX asset_added ON asset(created_at)
