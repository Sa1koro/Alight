-- v8: place names. A place row is one leaf of country / state / city / district, created on first use
-- from the built-in GeoNames data; path '' stands for "nothing known near there".
CREATE TABLE place (
    id        INTEGER PRIMARY KEY,
    path      TEXT NOT NULL UNIQUE,         -- names joined with '/', levels that do not exist left out
    city_path TEXT NOT NULL,                -- the same, without the district
    country   TEXT NOT NULL,
    state     TEXT NOT NULL,
    city      TEXT NOT NULL,
    district  TEXT NOT NULL,
    search    TEXT NOT NULL                 -- all of the above plus the Latin name
);
ALTER TABLE asset ADD COLUMN place_id INTEGER REFERENCES place(id);
CREATE INDEX asset_place ON asset(place_id);
-- Whoever changes the coordinates: the name is looked up again.
CREATE TRIGGER asset_relocated AFTER UPDATE OF latitude, longitude ON asset
WHEN NEW.latitude IS NOT OLD.latitude OR NEW.longitude IS NOT OLD.longitude
BEGIN UPDATE asset SET place_id = NULL WHERE id = NEW.id; END
