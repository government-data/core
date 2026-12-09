-- A lake that grows by pools (decision 0091, point 3; the load test of
-- 2026-12-09, finding 8).
--
-- The data drives a machine said it has when it joined (qd-join formats
-- and mounts a lake machine's data disks; qd-node sends how many): the
-- lake's layout gives every node each pool's drives. NULL for a machine
-- that said none, and for every earlier row.
ALTER TABLE public.machines ADD COLUMN drives integer CHECK (drives BETWEEN 1 AND 32);

-- The pools added to the lake beside its first (the main lake machine's),
-- each planned before any of its nodes joins: its name, its nodes' names in
-- order (one name with consecutive numbers when several, as RustFS names a
-- pool by one pattern), and once all of them are approved with the same
-- drives, when it formed and those drives. A formed pool keeps its place
-- for good: RustFS refuses to start without a pool it formatted. `position`
-- is the order the plans were made, the order of the lake's pools.
CREATE TABLE public.lake_pool_plans (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    position bigint GENERATED ALWAYS AS IDENTITY,
    name text NOT NULL UNIQUE CHECK (name ~ '^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$' AND name <> 'main'),
    nodes text[] NOT NULL CHECK (cardinality(nodes) BETWEEN 1 AND 16),
    defined_by uuid NOT NULL,
    defined_at timestamp with time zone NOT NULL,
    formed_at timestamp with time zone,
    drives integer CHECK (drives BETWEEN 1 AND 32),
    CHECK ((formed_at IS NULL) = (drives IS NULL))
);
