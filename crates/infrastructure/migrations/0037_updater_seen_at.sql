-- When the update agent last asked for its orders (`GET /updater/v1/orders`,
-- every minute): the agent's liveness, which Settings → Updates reads to say
-- it does not answer. Its state (`reported_at`) comes only on a phase change
-- or the hourly check. An expansion: a nullable column on the single row.
ALTER TABLE public.orq_updater
    ADD COLUMN seen_at timestamp with time zone;
