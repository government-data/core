-- Gold installed by the core (decision 0090, ruling of 2026-12-01 on gap
-- B): an `install` job with no dataset, over the version of the query
-- engine and the compiler its parameters name; one that ended done is the
-- record that gold is installed for them. The findings key the install
-- writes into the lake is generated here once and kept sealed with the
-- installation's key, as the sources' secrets are. Each check is replaced
-- in one statement, only widened: the previous version writes no
-- `install` job, and everything it writes still holds.
ALTER TABLE quality.jobs
    DROP CONSTRAINT jobs_kind_check,
    ADD CONSTRAINT jobs_kind_check
        CHECK (kind IN ('map', 'extract', 'evaluate', 'test_rule', 'maintain', 'tables',
                        'lake_tables', 'records', 'query', 'entity_key', 'catalog',
                        'install'));
ALTER TABLE quality.jobs
    DROP CONSTRAINT jobs_dataset_needed,
    ADD CONSTRAINT jobs_dataset_needed
        CHECK (dataset IS NOT NULL
               OR kind IN ('maintain', 'tables', 'lake_tables', 'records', 'query', 'entity_key',
                           'catalog', 'install'));

CREATE TABLE quality.findings_keys (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    sealed text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (tenant_id)
);

ALTER TABLE quality.findings_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.findings_keys FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.findings_keys
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());
