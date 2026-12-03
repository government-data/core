-- contract: v0.1.0 no longer uses it
-- The tenants' contraction for the quality module's schema (decisions 0076
-- point 7 and 0101): one installation is one organisation, and no version
-- from v0.1.0 on names a tenant. Row-level security's `isolation` policies
-- go, `tenant_id` goes from every table (the advisor links' of 0044 too,
-- 0076 point 8), the keys and foreign keys are rebuilt without it, and the
-- queue's functions and the cut's trigger read no tenant. A table that was
-- one row per tenant keeps one row, `id` always true, as `orq_updater`.
-- `public.current_tenant()` goes last: these migrations were its last
-- callers. The queue's own policies on `quality.jobs` (decision 0066:
-- `queue`, and `queue_machine`, which keeps a machine that may not work
-- away from the jobs) are not a tenant's and stay, with row-level security
-- enabled and no longer forced, so the application's role, the owner, is
-- not held by them. Every statement can run twice.

-- 1. The tenants' policies, and row-level security where only they held.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'advisors', 'bundle_refusals', 'cells', 'chain_starts',
        'configuration_checks', 'configuration_releases', 'console_results',
        'cuts', 'distribution_checks', 'entity_icd', 'entity_keys',
        'entity_lookups', 'event_cursors', 'field_quality', 'findings_keys',
        'group_metrics', 'job_bundles', 'job_reports', 'job_stats', 'jobs',
        'lake_tables', 'lookup_documents', 'person_advisors', 'queue_findings',
        'remediation_slas', 'rule_results', 'rule_tests', 'run_summary',
        'schedule_fires', 'schedules', 'source_records', 'source_tables',
        'sources', 'supervisor_offices', 'trino_holds']
    LOOP
        EXECUTE format('DROP POLICY IF EXISTS isolation ON quality.%I', t);
        EXECUTE format('ALTER TABLE quality.%I NO FORCE ROW LEVEL SECURITY', t);
        IF t <> 'jobs' THEN
            EXECUTE format('ALTER TABLE quality.%I DISABLE ROW LEVEL SECURITY', t);
        END IF;
    END LOOP;
END
$$;
-- Every row of the holds was the queue's to read, as without a policy.
DROP POLICY IF EXISTS queue ON quality.trino_holds;

-- 2. The functions that named `tenant_id`, before it goes.
CREATE OR REPLACE FUNCTION quality.queue_machine_state(p_name text) RETURNS text
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    v_state text;
BEGIN
    SELECT m.state INTO v_state FROM public.machines m
     WHERE m.name = p_name AND m.role = 'worker' AND m.state <> 'retired';
    RETURN coalesce(v_state, 'unknown');
END
$$;

DROP FUNCTION IF EXISTS quality.claim_job(text, text[], interval, interval);
CREATE FUNCTION quality.claim_job(p_worker text, p_kinds text[], p_lease interval, p_backoff interval)
    RETURNS TABLE (id uuid, kind text, dataset text, parameters jsonb, engine text, attempts integer)
    LANGUAGE plpgsql AS $$
BEGIN
    PERFORM quality.queue_check(true);
    PERFORM quality.release_expired(p_backoff);
    RETURN QUERY
    WITH next AS (
        SELECT j.id FROM quality.jobs j
        WHERE j.state = 'queued' AND j.not_before <= now() AND j.kind = ANY (p_kinds)
          AND NOT public.in_maintenance()
        ORDER BY j.priority DESC, j.created_at
        FOR UPDATE OF j SKIP LOCKED
        LIMIT 1
    )
    UPDATE quality.jobs j
    SET state = 'running', worker = p_worker, lease_until = now() + p_lease,
        attempts = j.attempts + 1, started_at = now(), error = NULL
    FROM next
    WHERE j.id = next.id
    RETURNING j.id, j.kind, j.dataset, j.parameters, j.engine, j.attempts;
END
$$;

DROP FUNCTION IF EXISTS quality.renew_job(uuid, uuid, text, interval);
CREATE OR REPLACE FUNCTION quality.renew_job(p_id uuid, p_worker text, p_lease interval)
    RETURNS boolean
    LANGUAGE plpgsql AS $$
BEGIN
    PERFORM quality.queue_check(false);
    UPDATE quality.jobs j SET lease_until = now() + p_lease
     WHERE j.id = p_id AND j.worker = p_worker AND j.state = 'running';
    RETURN FOUND;
END
$$;

DROP FUNCTION IF EXISTS quality.finish_job(uuid, uuid, text, text, interval);
CREATE OR REPLACE FUNCTION quality.finish_job(p_id uuid, p_worker text, p_error text, p_backoff interval)
    RETURNS boolean
    LANGUAGE plpgsql AS $$
BEGIN
    PERFORM quality.queue_check(false);
    UPDATE quality.jobs j
    SET state = CASE WHEN p_error IS NULL THEN 'done'
                     WHEN j.attempts >= j.max_attempts THEN 'failed' ELSE 'queued' END,
        not_before = CASE WHEN p_error IS NULL THEN j.not_before
                          ELSE now() + p_backoff * power(2, greatest(j.attempts - 1, 0)) END,
        finished_at = CASE WHEN p_error IS NULL OR j.attempts >= j.max_attempts THEN now() END,
        worker = NULL,
        lease_until = NULL,
        error = p_error
    WHERE j.id = p_id AND j.worker = p_worker AND j.state = 'running';
    RETURN FOUND;
END
$$;

GRANT EXECUTE ON FUNCTION quality.claim_job(text, text[], interval, interval),
    quality.renew_job(uuid, text, interval), quality.finish_job(uuid, text, text, interval)
    TO qd_queue;

CREATE OR REPLACE FUNCTION quality.cut_failed_step() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    last record;
BEGIN
    NEW.failed_step := NULL;
    NEW.failed_class := NULL;
    SELECT a.kind, a.class, a.done INTO last
      FROM (SELECT b.kind, r.error_class AS class, r.state = 'done' AS done,
                   b.created_at AS at
              FROM quality.job_bundles b
              LEFT JOIN quality.job_reports r ON r.run = b.run
             WHERE b.dataset = NEW.dataset
               AND (b.cut = NEW.cut AND b.kind IN ('extract', 'derive', 'evaluate')
                    OR b.cut IS NULL AND b.kind = 'prepare')
            UNION ALL
            SELECT x.kind, x.class, false, x.refused_at
              FROM quality.bundle_refusals x
             WHERE x.dataset = NEW.dataset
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

-- 3. The foreign keys that name `tenant_id` (and, on a second run, the
-- ones this migration makes).
ALTER TABLE quality.cells DROP CONSTRAINT IF EXISTS cells_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS cells_dataset_cut_fkey;
ALTER TABLE quality.console_results DROP CONSTRAINT IF EXISTS console_results_tenant_id_job_fkey, DROP CONSTRAINT IF EXISTS console_results_job_fkey;
ALTER TABLE quality.cuts DROP CONSTRAINT IF EXISTS cuts_tenant_id_schedule_id_fkey, DROP CONSTRAINT IF EXISTS cuts_schedule_id_fkey;
ALTER TABLE quality.distribution_checks DROP CONSTRAINT IF EXISTS distribution_checks_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS distribution_checks_dataset_cut_fkey;
ALTER TABLE quality.entity_icd DROP CONSTRAINT IF EXISTS entity_icd_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS entity_icd_dataset_cut_fkey;
ALTER TABLE quality.entity_lookups DROP CONSTRAINT IF EXISTS entity_lookups_tenant_id_job_fkey, DROP CONSTRAINT IF EXISTS entity_lookups_job_fkey;
ALTER TABLE quality.field_quality DROP CONSTRAINT IF EXISTS field_quality_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS field_quality_dataset_cut_fkey;
ALTER TABLE quality.group_metrics DROP CONSTRAINT IF EXISTS group_metrics_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS group_metrics_dataset_cut_fkey;
ALTER TABLE quality.job_stats DROP CONSTRAINT IF EXISTS job_stats_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS job_stats_dataset_cut_fkey;
ALTER TABLE quality.lookup_documents DROP CONSTRAINT IF EXISTS lookup_documents_tenant_id_job_fkey, DROP CONSTRAINT IF EXISTS lookup_documents_job_fkey;
ALTER TABLE quality.queue_findings DROP CONSTRAINT IF EXISTS queue_findings_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS queue_findings_dataset_cut_fkey;
ALTER TABLE quality.rule_results DROP CONSTRAINT IF EXISTS rule_results_tenant_id_dataset_cut_fkey, DROP CONSTRAINT IF EXISTS rule_results_dataset_cut_fkey;
ALTER TABLE quality.rule_tests DROP CONSTRAINT IF EXISTS rule_tests_tenant_id_job_fkey, DROP CONSTRAINT IF EXISTS rule_tests_job_fkey;
ALTER TABLE quality.source_records DROP CONSTRAINT IF EXISTS source_records_tenant_id_job_fkey, DROP CONSTRAINT IF EXISTS source_records_job_fkey;
ALTER TABLE quality.source_tables DROP CONSTRAINT IF EXISTS source_tables_tenant_id_source_fkey, DROP CONSTRAINT IF EXISTS source_tables_source_fkey;

-- 4. `tenant_id` out of every table; its keys and defaults go with it.
ALTER TABLE quality.advisors DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.bundle_refusals DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.cells DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.chain_starts DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.configuration_checks DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.configuration_releases DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.console_results DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.cuts DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.distribution_checks DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.entity_icd DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.entity_keys DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.entity_lookups DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.event_cursors DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.field_quality DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.findings_keys DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.group_metrics DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.job_bundles DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.job_reports DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.job_stats DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.jobs DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.lake_tables DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.lookup_documents DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.person_advisors DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.queue_findings DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.remediation_slas DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.rule_results DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.rule_tests DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.run_summary DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.schedule_fires DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.schedules DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.source_records DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.source_tables DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.sources DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.supervisor_offices DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE quality.trino_holds DROP COLUMN IF EXISTS tenant_id;

-- 5. One row per installation where there was one per tenant.
ALTER TABLE quality.entity_keys
    ADD COLUMN IF NOT EXISTS id boolean DEFAULT true NOT NULL CONSTRAINT entity_keys_id_check CHECK (id);
ALTER TABLE quality.findings_keys
    ADD COLUMN IF NOT EXISTS id boolean DEFAULT true NOT NULL CONSTRAINT findings_keys_id_check CHECK (id);
ALTER TABLE quality.lake_tables
    ADD COLUMN IF NOT EXISTS id boolean DEFAULT true NOT NULL CONSTRAINT lake_tables_id_check CHECK (id);
ALTER TABLE quality.trino_holds
    ADD COLUMN IF NOT EXISTS id boolean DEFAULT true NOT NULL CONSTRAINT trino_holds_id_check CHECK (id);
ALTER TABLE quality.entity_keys
    DROP CONSTRAINT IF EXISTS entity_keys_pkey, ADD CONSTRAINT entity_keys_pkey PRIMARY KEY (id);
ALTER TABLE quality.findings_keys
    DROP CONSTRAINT IF EXISTS findings_keys_pkey, ADD CONSTRAINT findings_keys_pkey PRIMARY KEY (id);
ALTER TABLE quality.lake_tables
    DROP CONSTRAINT IF EXISTS lake_tables_pkey, ADD CONSTRAINT lake_tables_pkey PRIMARY KEY (id);
ALTER TABLE quality.trino_holds
    DROP CONSTRAINT IF EXISTS trino_holds_pkey, ADD CONSTRAINT trino_holds_pkey PRIMARY KEY (id);

-- 6. The keys rebuilt without it.
ALTER TABLE quality.cuts
    DROP CONSTRAINT IF EXISTS cuts_tenant_id_dataset_cut_key, DROP CONSTRAINT IF EXISTS cuts_dataset_cut_key,
    ADD CONSTRAINT cuts_dataset_cut_key UNIQUE (dataset, cut);
ALTER TABLE quality.remediation_slas
    DROP CONSTRAINT IF EXISTS remediation_slas_tenant_id_dataset_dimension_grp_key, DROP CONSTRAINT IF EXISTS remediation_slas_dataset_dimension_grp_key,
    ADD CONSTRAINT remediation_slas_dataset_dimension_grp_key UNIQUE NULLS NOT DISTINCT (dataset, dimension, grp);
ALTER TABLE quality.sources
    DROP CONSTRAINT IF EXISTS sources_tenant_id_name_key, DROP CONSTRAINT IF EXISTS sources_name_key,
    ADD CONSTRAINT sources_name_key UNIQUE (name);
ALTER TABLE quality.advisors
    DROP CONSTRAINT IF EXISTS advisors_pkey,
    ADD CONSTRAINT advisors_pkey PRIMARY KEY (code);
ALTER TABLE quality.bundle_refusals
    DROP CONSTRAINT IF EXISTS bundle_refusals_pkey,
    ADD CONSTRAINT bundle_refusals_pkey PRIMARY KEY (run);
ALTER TABLE quality.cells
    DROP CONSTRAINT IF EXISTS cells_pkey,
    ADD CONSTRAINT cells_pkey PRIMARY KEY (dataset, cut, cell);
ALTER TABLE quality.chain_starts
    DROP CONSTRAINT IF EXISTS chain_starts_pkey,
    ADD CONSTRAINT chain_starts_pkey PRIMARY KEY (job);
ALTER TABLE quality.configuration_checks
    DROP CONSTRAINT IF EXISTS configuration_checks_pkey,
    ADD CONSTRAINT configuration_checks_pkey PRIMARY KEY (platform_version);
ALTER TABLE quality.configuration_releases
    DROP CONSTRAINT IF EXISTS configuration_releases_pkey,
    ADD CONSTRAINT configuration_releases_pkey PRIMARY KEY (version);
ALTER TABLE quality.console_results
    DROP CONSTRAINT IF EXISTS console_results_pkey,
    ADD CONSTRAINT console_results_pkey PRIMARY KEY (job);
ALTER TABLE quality.cuts
    DROP CONSTRAINT IF EXISTS cuts_pkey,
    ADD CONSTRAINT cuts_pkey PRIMARY KEY (id);
ALTER TABLE quality.distribution_checks
    DROP CONSTRAINT IF EXISTS distribution_checks_pkey,
    ADD CONSTRAINT distribution_checks_pkey PRIMARY KEY (dataset, cut, variable, dimension, grp);
ALTER TABLE quality.entity_icd
    DROP CONSTRAINT IF EXISTS entity_icd_pkey,
    ADD CONSTRAINT entity_icd_pkey PRIMARY KEY (dataset, cut, entity);
ALTER TABLE quality.entity_lookups
    DROP CONSTRAINT IF EXISTS entity_lookups_pkey,
    ADD CONSTRAINT entity_lookups_pkey PRIMARY KEY (job);
ALTER TABLE quality.event_cursors
    DROP CONSTRAINT IF EXISTS event_cursors_pkey,
    ADD CONSTRAINT event_cursors_pkey PRIMARY KEY (topic, version);
ALTER TABLE quality.field_quality
    DROP CONSTRAINT IF EXISTS field_quality_pkey,
    ADD CONSTRAINT field_quality_pkey PRIMARY KEY (dataset, cut, field);
ALTER TABLE quality.group_metrics
    DROP CONSTRAINT IF EXISTS group_metrics_pkey,
    ADD CONSTRAINT group_metrics_pkey PRIMARY KEY (dataset, cut, dimension, grp);
ALTER TABLE quality.job_bundles
    DROP CONSTRAINT IF EXISTS job_bundles_pkey,
    ADD CONSTRAINT job_bundles_pkey PRIMARY KEY (run);
ALTER TABLE quality.job_reports
    DROP CONSTRAINT IF EXISTS job_reports_pkey,
    ADD CONSTRAINT job_reports_pkey PRIMARY KEY (run);
ALTER TABLE quality.job_stats
    DROP CONSTRAINT IF EXISTS job_stats_pkey,
    ADD CONSTRAINT job_stats_pkey PRIMARY KEY (dataset, cut, stage);
ALTER TABLE quality.jobs
    DROP CONSTRAINT IF EXISTS jobs_pkey,
    ADD CONSTRAINT jobs_pkey PRIMARY KEY (id);
ALTER TABLE quality.lookup_documents
    DROP CONSTRAINT IF EXISTS lookup_documents_pkey,
    ADD CONSTRAINT lookup_documents_pkey PRIMARY KEY (job);
ALTER TABLE quality.person_advisors
    DROP CONSTRAINT IF EXISTS person_advisors_pkey,
    ADD CONSTRAINT person_advisors_pkey PRIMARY KEY (account);
ALTER TABLE quality.queue_findings
    DROP CONSTRAINT IF EXISTS queue_findings_pkey,
    ADD CONSTRAINT queue_findings_pkey PRIMARY KEY (dataset, cut, dimension, grp, since);
ALTER TABLE quality.rule_results
    DROP CONSTRAINT IF EXISTS rule_results_pkey,
    ADD CONSTRAINT rule_results_pkey PRIMARY KEY (dataset, cut, rule);
ALTER TABLE quality.rule_tests
    DROP CONSTRAINT IF EXISTS rule_tests_pkey,
    ADD CONSTRAINT rule_tests_pkey PRIMARY KEY (job);
ALTER TABLE quality.run_summary
    DROP CONSTRAINT IF EXISTS run_summary_pkey,
    ADD CONSTRAINT run_summary_pkey PRIMARY KEY (dataset, cut);
ALTER TABLE quality.schedule_fires
    DROP CONSTRAINT IF EXISTS schedule_fires_pkey,
    ADD CONSTRAINT schedule_fires_pkey PRIMARY KEY (schedule, fire_at);
ALTER TABLE quality.schedules
    DROP CONSTRAINT IF EXISTS schedules_pkey,
    ADD CONSTRAINT schedules_pkey PRIMARY KEY (id);
ALTER TABLE quality.source_records
    DROP CONSTRAINT IF EXISTS source_records_pkey,
    ADD CONSTRAINT source_records_pkey PRIMARY KEY (job);
ALTER TABLE quality.source_tables
    DROP CONSTRAINT IF EXISTS source_tables_pkey,
    ADD CONSTRAINT source_tables_pkey PRIMARY KEY (source);
ALTER TABLE quality.sources
    DROP CONSTRAINT IF EXISTS sources_pkey,
    ADD CONSTRAINT sources_pkey PRIMARY KEY (id);
ALTER TABLE quality.supervisor_offices
    DROP CONSTRAINT IF EXISTS supervisor_offices_pkey,
    ADD CONSTRAINT supervisor_offices_pkey PRIMARY KEY (account, office);
CREATE INDEX IF NOT EXISTS advisors_email ON quality.advisors USING btree (email);

-- 7. The foreign keys rebuilt without it.
ALTER TABLE quality.cells
    ADD CONSTRAINT cells_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.console_results
    ADD CONSTRAINT console_results_job_fkey FOREIGN KEY (job)
        REFERENCES quality.jobs (id) ON DELETE CASCADE;
ALTER TABLE quality.cuts
    ADD CONSTRAINT cuts_schedule_id_fkey FOREIGN KEY (schedule_id)
        REFERENCES quality.schedules (id);
ALTER TABLE quality.distribution_checks
    ADD CONSTRAINT distribution_checks_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.entity_icd
    ADD CONSTRAINT entity_icd_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.entity_lookups
    ADD CONSTRAINT entity_lookups_job_fkey FOREIGN KEY (job)
        REFERENCES quality.jobs (id) ON DELETE CASCADE;
ALTER TABLE quality.field_quality
    ADD CONSTRAINT field_quality_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.group_metrics
    ADD CONSTRAINT group_metrics_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.job_stats
    ADD CONSTRAINT job_stats_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.lookup_documents
    ADD CONSTRAINT lookup_documents_job_fkey FOREIGN KEY (job)
        REFERENCES quality.jobs (id) ON DELETE CASCADE;
ALTER TABLE quality.queue_findings
    ADD CONSTRAINT queue_findings_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.rule_results
    ADD CONSTRAINT rule_results_dataset_cut_fkey FOREIGN KEY (dataset, cut)
        REFERENCES quality.run_summary (dataset, cut) ON DELETE CASCADE;
ALTER TABLE quality.rule_tests
    ADD CONSTRAINT rule_tests_job_fkey FOREIGN KEY (job)
        REFERENCES quality.jobs (id) ON DELETE CASCADE;
ALTER TABLE quality.source_records
    ADD CONSTRAINT source_records_job_fkey FOREIGN KEY (job)
        REFERENCES quality.jobs (id) ON DELETE CASCADE;
ALTER TABLE quality.source_tables
    ADD CONSTRAINT source_tables_source_fkey FOREIGN KEY (source)
        REFERENCES quality.sources (name) ON DELETE CASCADE;

-- 8. Nothing calls it any more: the core's tables lost their defaults on it
-- (core migration 0042) and these, their columns.
DROP FUNCTION IF EXISTS public.current_tenant();
