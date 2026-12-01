-- A person's read of a dataset's silver through Trino, as the engine
-- reports it (decision 0089's amendment of 2026-12-01; decision 0070):
-- `silver_read` rows carry the statement's SHA-256, never its text. The
-- column is appended to the chain's encoding (decision 0070, point 3): a
-- NULL is absent, so every earlier row keeps its hash.
ALTER TABLE public.admin_audit_events ADD COLUMN statement_digest text;

-- One row per query and dataset: the engine may report a query again, and
-- a second insert fails whole (its seal of the head rolls back with it).
CREATE UNIQUE INDEX admin_audit_events_silver_read
    ON public.admin_audit_events (tenant_id, reference, resource)
    WHERE event_type = 'silver_read';

CREATE OR REPLACE FUNCTION public.audit_row_v1(prev bytea, seq bigint, r public.admin_audit_events)
RETURNS bytea LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE AS $$
BEGIN
    RETURN convert_to('qd-audit-chain/1', 'UTF8') || prev || int8send(seq)
        || public.audit_chain_field('tenant_id', convert_to(r.tenant_id::text, 'UTF8'))
        || public.audit_chain_field('id', convert_to(r.id::text, 'UTF8'))
        || public.audit_chain_field('event_type', convert_to(r.event_type, 'UTF8'))
        || public.audit_chain_field('admin_id', convert_to(r.admin_id::text, 'UTF8'))
        || public.audit_chain_field('email_attempted', convert_to(r.email_attempted, 'UTF8'))
        || public.audit_chain_field('ip', convert_to(r.ip, 'UTF8'))
        || public.audit_chain_field('user_agent', convert_to(r.user_agent, 'UTF8'))
        || public.audit_chain_field('occurred_at',
               int8send((extract(epoch FROM r.occurred_at) * 1000000)::bigint))
        || public.audit_chain_field('action', convert_to(r.action, 'UTF8'))
        || public.audit_chain_field('resource', convert_to(r.resource, 'UTF8'))
        || public.audit_chain_field('service_account', convert_to(r.service_account, 'UTF8'))
        || public.audit_chain_field('job_id', convert_to(r.job_id::text, 'UTF8'))
        || public.audit_chain_field('purpose', convert_to(r.purpose, 'UTF8'))
        || public.audit_chain_field('reference', convert_to(r.reference, 'UTF8'))
        || public.audit_chain_field('rows_shown', int8send(r.rows_shown::bigint))
        || public.audit_chain_field('fields_shown', public.audit_chain_texts(r.fields_shown))
        || public.audit_chain_field('statement_digest', convert_to(r.statement_digest, 'UTF8'));
END
$$;
