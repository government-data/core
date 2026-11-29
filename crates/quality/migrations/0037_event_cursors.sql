-- How far the core has applied the orchestrator's events to its jobs
-- (decision 0090, ruling 99): one cursor per topic and version, the seq of
-- the last event applied, kept by the core itself. Only adds.

CREATE TABLE quality.event_cursors (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    topic text NOT NULL,
    version integer NOT NULL,
    seq bigint NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (tenant_id, topic, version)
);

ALTER TABLE quality.event_cursors ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.event_cursors FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.event_cursors
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());
