-- The step a failed cut failed at (decision 0090). A cut's chain runs
-- prepare, extract, derive and evaluate under its extraction job, so the
-- job alone cannot say which step failed. The bundle route keeps each run
-- it refused to compile, with the class it answered. When a cut turns
-- failed, the last step asked for it (a bundle pinned or refused,
-- whichever is later; `prepare` names no cut, so its dataset's) is the
-- step it failed at, and the class the core refused it with, or its run
-- reported, the cause. Names and classes only. Only added: the previous
-- version neither writes nor reads them.
CREATE TABLE quality.bundle_refusals (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    run text NOT NULL,
    kind text NOT NULL,
    dataset text,
    cut date,
    class text NOT NULL,
    refused_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (tenant_id, run)
);

ALTER TABLE quality.bundle_refusals ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.bundle_refusals FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.bundle_refusals
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());

ALTER TABLE quality.cuts
    ADD COLUMN failed_step text,
    ADD COLUMN failed_class text;

-- As the tables' owner: whoever fails a cut need not read the bundles. It
-- reads only the cut's tenant's rows, of its dataset and date.
CREATE FUNCTION quality.cut_failed_step() RETURNS trigger LANGUAGE plpgsql
    SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    last record;
BEGIN
    NEW.failed_step := NULL;
    NEW.failed_class := NULL;
    SELECT a.kind, a.class, a.done INTO last
      FROM (SELECT b.kind, r.error_class AS class, r.state = 'done' AS done,
                   b.created_at AS at
              FROM quality.job_bundles b
              LEFT JOIN quality.job_reports r
                ON r.tenant_id = b.tenant_id AND r.run = b.run
             WHERE b.tenant_id = NEW.tenant_id AND b.dataset = NEW.dataset
               AND (b.cut = NEW.cut AND b.kind IN ('extract', 'derive', 'evaluate')
                    OR b.cut IS NULL AND b.kind = 'prepare')
            UNION ALL
            SELECT x.kind, x.class, false, x.refused_at
              FROM quality.bundle_refusals x
             WHERE x.tenant_id = NEW.tenant_id AND x.dataset = NEW.dataset
               AND (x.cut = NEW.cut AND x.kind IN ('extract', 'derive', 'evaluate')
                    OR x.cut IS NULL AND x.kind = 'prepare')) a
     ORDER BY a.at DESC
     LIMIT 1;
    -- A last step that ended done did not fail: the cut failed before the
    -- next one was asked, and says no step.
    IF FOUND AND last.done IS NOT TRUE THEN
        NEW.failed_step := last.kind;
        NEW.failed_class := last.class;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER cuts_failed_step BEFORE UPDATE OF state ON quality.cuts
    FOR EACH ROW
    WHEN (NEW.state = 'failed' AND OLD.state IS DISTINCT FROM 'failed')
    EXECUTE FUNCTION quality.cut_failed_step();
