-- Data buckets (quality decision 0114, amendment of 2026-12-22): buckets of
-- the platform's lake an administrator marked as holding the entity's data
-- files, which a module may read from (a files source's location). Never
-- an internal bucket (the warehouse, `qd-…`: stores, backups, logs,
-- metrics). Marked and unmarked from Settings → Lake, audited.
CREATE TABLE public.lake_data_buckets (
    bucket text PRIMARY KEY
        CHECK (bucket ~ '^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$' AND bucket NOT LIKE 'qd-%'),
    marked_by uuid NOT NULL,
    marked_at timestamp with time zone NOT NULL DEFAULT now()
);

-- What a module reads, or asks to read, of a bucket: one claim per module
-- and holder (quality's `source/<name>`, a configuration release's
-- declared source too), its prefix (empty: the whole bucket). A claim on a
-- bucket not marked yet is the module asking for it: Settings → Lake shows
-- it pending, for an administrator to mark (only one marks buckets). A
-- bucket with claims is not unmarked; a module's read keys cover only a
-- prefix under one of its claims on a marked bucket.
CREATE TABLE public.lake_data_bucket_claims (
    module text NOT NULL CHECK (module ~ '^[a-z0-9][a-z0-9-]{0,62}$'),
    holder text NOT NULL CHECK (holder ~ '^[A-Za-z0-9._:/-]{1,200}$'),
    bucket text NOT NULL
        CHECK (bucket ~ '^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$' AND bucket NOT LIKE 'qd-%'),
    prefix text NOT NULL CHECK (length(prefix) <= 512),
    claimed_at timestamp with time zone NOT NULL DEFAULT now(),
    PRIMARY KEY (module, holder)
);
CREATE INDEX lake_data_bucket_claims_by_bucket ON public.lake_data_bucket_claims (bucket);
