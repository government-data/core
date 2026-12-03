-- A dataset's SLAs saved queue its `slas` job (decision 0089, point 2.2
-- and the ruling of 2026-12-03), which writes them to gold and rewrites
-- the remediation queues chart of its current cuts. The check is replaced
-- in one statement, only widened: the previous version writes no `slas`
-- job, and everything it writes still holds. An `slas` job names its
-- dataset, so `jobs_dataset_needed` stays.
ALTER TABLE quality.jobs
    DROP CONSTRAINT jobs_kind_check,
    ADD CONSTRAINT jobs_kind_check
        CHECK (kind IN ('map', 'extract', 'evaluate', 'test_rule', 'maintain', 'tables',
                        'lake_tables', 'records', 'query', 'entity_key', 'catalog',
                        'install', 'slas'));
