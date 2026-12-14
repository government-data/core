-- The lake's one-time move into pools (core decision 0110): a lake of one
-- disk (and its DRBD copies) moved into a pool of four machines of one disk
-- each. One row per move asked, in order; at most one open (planned,
-- replicating or frozen) or switched; an aborted one stays as history.
CREATE TABLE public.lake_moves (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    pool text NOT NULL REFERENCES public.lake_pool_plans (name),
    state text NOT NULL CHECK (state IN ('planned', 'replicating', 'frozen', 'switched', 'done', 'aborted')),
    started_by uuid NOT NULL,
    started_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    frozen_at timestamp with time zone,
    switched_at timestamp with time zone,
    error text,
    progress text
);

-- One move that is not aborted: the lake moves once.
CREATE UNIQUE INDEX lake_moves_one ON public.lake_moves ((true)) WHERE state <> 'aborted';

-- A pool leaving the lake of pools (core decision 0110): RustFS keeps a
-- table bucket's catalog in a hidden prefix a decommission does not move,
-- so writes pause, the tables' current metadata and the buckets' rules are
-- kept here (`settle`, the adapter's move/settle body), the pool leaves and
-- the catalog is made again on the pools left. At most one not settled.
CREATE TABLE public.lake_pool_handovers (
    pool text PRIMARY KEY REFERENCES public.lake_pool_plans (name),
    state text NOT NULL CHECK (state IN ('pausing', 'kept', 'settled')),
    paused_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    settle text,
    error text
);

CREATE UNIQUE INDEX lake_pool_handovers_one ON public.lake_pool_handovers ((true)) WHERE state <> 'settled';
