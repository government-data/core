-- The lake's rollback point for an update (2026-12-13, the user's ruling:
-- no dump of the lake when another copy is up to date): one copy kept
-- apart while the update runs, and, when the update is restored, that copy
-- taking the lake back while the machine that held it steps down and syncs
-- from it. `rollback` is the node's part in it (aside: to be disconnected;
-- apart: disconnected; take: takes the lake; step_down: leaves it;
-- rejoin: syncs from the copy, its own writes discarded), `rollback_for`
-- the update's id. Both empty the rest of the time.
ALTER TABLE public.lake_drbd_nodes
    ADD COLUMN rollback text CHECK (rollback IN ('aside', 'apart', 'take', 'step_down', 'rejoin')),
    ADD COLUMN rollback_for text;
