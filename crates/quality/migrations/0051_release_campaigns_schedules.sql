-- The campaigns and schedules a configuration release carries (quality-sdk
-- decision 0025, point 5): kept with the release until it reaches `main`,
-- then created once each. A schedule made from a release keeps its file's
-- name, so it is made once. Only added.
ALTER TABLE quality.configuration_releases ADD COLUMN extras jsonb;
ALTER TABLE quality.schedules ADD COLUMN release_name text;
CREATE UNIQUE INDEX schedules_release_name ON quality.schedules (release_name)
    WHERE release_name IS NOT NULL;
