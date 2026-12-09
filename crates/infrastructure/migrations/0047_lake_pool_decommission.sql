-- A pool taken out of the lake (core decision 0108, Open: a pool's
-- decommission). A person starts its decommission (RustFS moves every
-- object onto the other pools), may cancel it, and once it is complete
-- removes the pool: it leaves the lake's layout for good and its machines
-- wait to be retired. Only a formed pool is decommissioned or removed.
ALTER TABLE public.lake_pool_plans
    ADD COLUMN decommission_started_at timestamp with time zone,
    ADD COLUMN removed_at timestamp with time zone,
    ADD CONSTRAINT lake_pool_plans_out_once_formed CHECK (
        (decommission_started_at IS NULL AND removed_at IS NULL) OR formed_at IS NOT NULL
    );
