-- A renewal of a machine's certificate asked by a person on the master
-- (`qd renew`, 2026-12-11): the node agent sees it in its next answer of
-- the core (role-state, or the master's node's revoked list) and renews at
-- once; the renewal clears it. Never asked of a machine whose certificate
-- before its last renewal is still in its grace (migration 0051).
ALTER TABLE public.machines ADD COLUMN renew_requested_at timestamp with time zone;
