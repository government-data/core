-- Layers per bucket (quality decision 0114, amendment of 2026-12-22,
-- later): a data bucket an administrator marked for layers holds datasets'
-- tables (bronze, silver, rejects, gold) in its own table catalog, read and
-- written by the query engine with the bucket's own key: never another
-- bucket's. The key is made when the bucket is marked, its secret sealed
-- with the settings' key; its revision tells the quality module to make
-- the bucket's catalogs again. Unmarking the data bucket (refused while it
-- holds tables) deletes the row, so these go with it.
ALTER TABLE public.lake_data_buckets
    ADD COLUMN layers_by uuid,
    ADD COLUMN layers_at timestamp with time zone,
    ADD COLUMN engine_access_key text,
    ADD COLUMN engine_secret_key text,
    ADD COLUMN engine_revision bigint NOT NULL DEFAULT 0,
    ADD CONSTRAINT lake_data_buckets_layers_whole CHECK (
        (layers_at IS NULL AND engine_access_key IS NULL AND engine_secret_key IS NULL)
        OR (layers_at IS NOT NULL AND layers_by IS NOT NULL
            AND engine_access_key IS NOT NULL AND engine_secret_key IS NOT NULL
            AND engine_revision > 0)
    ),
    ADD CONSTRAINT lake_data_buckets_layers_name CHECK (
        layers_at IS NULL OR (bucket <> 'maint' AND bucket NOT LIKE 'maint-%')
    );
