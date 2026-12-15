-- The lake's one disk under DRBD (core decision 0109): each lake machine
-- that is a node of the resource, its DRBD node id, where it is in its
-- life, a planned switch asked of it, and what its node agent last said
-- (qd-lake-drbd status: DRBD's own status, the sizes, the promoter).
-- A row goes with its machine's retirement; a node that left keeps its row
-- (state `left`) so it is not made a node again.
CREATE TABLE public.lake_drbd_nodes (
    machine_id uuid PRIMARY KEY REFERENCES public.machines(id) ON DELETE CASCADE,
    node_id smallint NOT NULL UNIQUE CHECK (node_id BETWEEN 0 AND 30),
    state text NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'leaving', 'left')),
    evict boolean NOT NULL DEFAULT false,
    report jsonb,
    reported_at timestamp with time zone,
    assigned_at timestamp with time zone NOT NULL DEFAULT now()
);

-- The lake's floating address (`10.0.0.50/24`), which its primary holds;
-- one row at most.
CREATE TABLE public.lake_drbd_settings (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    address text CHECK (address ~ '^[0-9]{1,3}(\.[0-9]{1,3}){3}/[0-9]{1,2}$'),
    updated_at timestamp with time zone NOT NULL DEFAULT now()
);
