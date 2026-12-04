-- The sources an entity's configuration release declares (quality-sdk
-- decision 0025, point 4): a driver and the fields that are not secret,
-- with the release that last declared each. An administrator finds them
-- prefilled and writes the user and password; that saves the source, in
-- `sources`. A declaration never changes a source that exists. Only added.
CREATE TABLE quality.declared_sources (
    name text PRIMARY KEY CHECK (name ~ '^[a-z][a-z0-9_]{0,62}$'),
    driver text NOT NULL,
    fields jsonb NOT NULL DEFAULT '{}',
    version text NOT NULL,
    declared_at timestamp with time zone DEFAULT now() NOT NULL
);
