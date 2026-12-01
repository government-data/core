-- A source's Trino catalog made by a `catalog` job (decision 0090, point
-- 7.5): a job with no dataset, over the source its parameters name. Each
-- check is replaced in one statement, only widened: the previous version
-- writes no `catalog` job, and everything it writes still holds.
ALTER TABLE quality.jobs
    DROP CONSTRAINT jobs_kind_check,
    ADD CONSTRAINT jobs_kind_check
        CHECK (kind IN ('map', 'extract', 'evaluate', 'test_rule', 'maintain', 'tables',
                        'lake_tables', 'records', 'query', 'entity_key', 'catalog'));
ALTER TABLE quality.jobs
    DROP CONSTRAINT jobs_dataset_needed,
    ADD CONSTRAINT jobs_dataset_needed
        CHECK (dataset IS NOT NULL
               OR kind IN ('maintain', 'tables', 'lake_tables', 'records', 'query', 'entity_key',
                           'catalog'));
