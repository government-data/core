-- The request an audit event was written in (sdk decision 0027's request
-- id, carried across Traefik, the core and the modules): the id of the
-- request the core served, which a module's call to the core forwards
-- from the request it served in turn, so a module's event names the
-- person's original request. NULL for an event written outside a request
-- (a scheduled task, the update agent's rounds) and for every earlier row.
-- Appended to the chain's encoding (decision 0070, point 3): a NULL is
-- absent, so every earlier row keeps its hash.
ALTER TABLE public.admin_audit_events ADD COLUMN request_id text;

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
        || public.audit_chain_field('statement_digest', convert_to(r.statement_digest, 'UTF8'))
        || public.audit_chain_field('request_id', convert_to(r.request_id, 'UTF8'));
END
$$;
