-- contract: v0.1.0 no longer uses it
-- The lake's warehouse is `qd-lake` (decision 0101): one fixed name, no
-- longer `qd-tenant-<id>`. A row under another name describes a bucket
-- that is no longer the warehouse; the next reconcile writes the
-- warehouse's own. Idempotent.
DELETE FROM public.lake_replication WHERE warehouse <> 'qd-lake';

ALTER TABLE public.lake_replication
    DROP CONSTRAINT IF EXISTS lake_replication_warehouse_check,
    ADD CONSTRAINT lake_replication_warehouse_check CHECK (warehouse = 'qd-lake');
