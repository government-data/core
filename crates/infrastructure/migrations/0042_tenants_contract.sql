-- contract: v0.1.0 no longer uses it
-- The tenants' contraction for the core's schema (decisions 0076 point 7 and
-- 0101): one installation is one organisation, and no version from v0.1.0
-- on names a tenant. Row-level security and its policies go, `tenant_id`
-- goes from every table but the audit chain's (0076 point 6:
-- `admin_audit_events.tenant_id` and `audit_chain_heads` stay, so every
-- stored row still verifies), the keys and foreign keys are rebuilt without
-- it, and `public.tenants`, `login_handoffs`, `tenants_with_email()` and the
-- foreign keys to `tenants` go. `current_tenant()` stays here: the quality
-- module's earlier migrations still call it when an installation is made,
-- and its own contraction drops it. Every statement can run twice.

-- 1. Row-level security and its policies.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'admin_audit_events', 'admin_oauth_identities', 'admin_password_resets',
        'admin_sessions', 'admin_users', 'audit_chain_checks', 'audit_chain_heads',
        'iam_attachments', 'iam_group_members', 'iam_groups', 'iam_policies',
        'join_tokens', 'lake_replication', 'lake_root_keys', 'login_handoffs',
        'machine_alerts', 'machines', 'oauth_pending_authorizations',
        'oidc_authorization_codes', 'oidc_clients', 'service_accounts',
        'system_settings']
    LOOP
        IF to_regclass('public.' || t) IS NOT NULL THEN
            EXECUTE format('DROP POLICY IF EXISTS isolation ON public.%I', t);
            EXECUTE format('ALTER TABLE public.%I NO FORCE ROW LEVEL SECURITY', t);
            EXECUTE format('ALTER TABLE public.%I DISABLE ROW LEVEL SECURITY', t);
        END IF;
    END LOOP;
END
$$;

-- 2. The online edition's leftovers.
DROP TABLE IF EXISTS public.login_handoffs;
DROP FUNCTION IF EXISTS public.tenants_with_email(text, text);

-- 3. The audit chain keeps its column, without a default that asks for a
-- tenant: its rows are the one organisation's, the main tenant's id they
-- always hashed.
ALTER TABLE public.admin_audit_events
    ALTER COLUMN tenant_id SET DEFAULT '00000000-0000-0000-0000-000000000001'::uuid;
ALTER TABLE public.audit_chain_heads
    ALTER COLUMN tenant_id SET DEFAULT '00000000-0000-0000-0000-000000000001'::uuid;

-- 4. A change of permissions is told without a tenant (the listener reads
-- no payload), as `notify_module_permissions` does.
CREATE OR REPLACE FUNCTION public.notify_permissions() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    PERFORM pg_notify('permissions', '');
    RETURN NULL;
END;
$$;

-- 5. The foreign keys that name `tenant_id`.
ALTER TABLE public.oidc_authorization_codes
    DROP CONSTRAINT IF EXISTS oidc_authorization_codes_tenant_id_client_id_fkey,
    DROP CONSTRAINT IF EXISTS oidc_authorization_codes_client_id_fkey;
DO $$
DECLARE
    c record;
BEGIN
    FOR c IN SELECT conrelid::regclass AS tbl, conname FROM pg_constraint
              WHERE contype = 'f' AND confrelid = to_regclass('public.tenants')
    LOOP
        EXECUTE format('ALTER TABLE %s DROP CONSTRAINT %I', c.tbl, c.conname);
    END LOOP;
END
$$;
DROP TABLE IF EXISTS public.tenants;

-- 6. `tenant_id` out of every other table; its keys and indexes go with it.
ALTER TABLE public.admin_oauth_identities DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.admin_password_resets DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.admin_sessions DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.admin_users DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.audit_chain_checks DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.iam_attachments DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.iam_group_members DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.iam_groups DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.iam_policies DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.join_tokens DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.lake_replication DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.lake_root_keys DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.machine_alerts DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.machines DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.oauth_pending_authorizations DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.oidc_authorization_codes DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.oidc_clients DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.service_accounts DROP COLUMN IF EXISTS tenant_id;
ALTER TABLE public.system_settings DROP COLUMN IF EXISTS tenant_id;

-- 7. The keys rebuilt without it (dropped and made again, so that a second
-- run finds them as the first left them).
ALTER TABLE public.admin_oauth_identities
    DROP CONSTRAINT IF EXISTS admin_oauth_identities_pkey,
    ADD CONSTRAINT admin_oauth_identities_pkey PRIMARY KEY (provider, subject);
ALTER TABLE public.admin_users
    DROP CONSTRAINT IF EXISTS admin_users_email_key,
    ADD CONSTRAINT admin_users_email_key UNIQUE (email);
ALTER TABLE public.iam_attachments
    DROP CONSTRAINT IF EXISTS iam_attachments_pkey,
    ADD CONSTRAINT iam_attachments_pkey PRIMARY KEY (principal_kind, principal_id, policy);
ALTER TABLE public.iam_groups
    DROP CONSTRAINT IF EXISTS iam_groups_name_key,
    ADD CONSTRAINT iam_groups_name_key UNIQUE (name);
ALTER TABLE public.iam_policies
    DROP CONSTRAINT IF EXISTS iam_policies_pkey,
    ADD CONSTRAINT iam_policies_pkey PRIMARY KEY (name);
ALTER TABLE public.machine_alerts
    DROP CONSTRAINT IF EXISTS machine_alerts_fingerprint,
    ADD CONSTRAINT machine_alerts_fingerprint UNIQUE NULLS NOT DISTINCT (machine_id, fingerprint);
ALTER TABLE public.oidc_clients
    DROP CONSTRAINT IF EXISTS oidc_clients_pkey,
    ADD CONSTRAINT oidc_clients_pkey PRIMARY KEY (client_id);
ALTER TABLE public.oidc_authorization_codes
    ADD CONSTRAINT oidc_authorization_codes_client_id_fkey FOREIGN KEY (client_id)
        REFERENCES public.oidc_clients (client_id) ON DELETE CASCADE;
ALTER TABLE public.service_accounts
    DROP CONSTRAINT IF EXISTS service_accounts_owner_id_name_key,
    ADD CONSTRAINT service_accounts_owner_id_name_key UNIQUE (owner_id, name);
ALTER TABLE public.system_settings
    DROP CONSTRAINT IF EXISTS system_settings_pkey,
    ADD CONSTRAINT system_settings_pkey PRIMARY KEY (section);

CREATE UNIQUE INDEX IF NOT EXISTS lake_replication_warehouse
    ON public.lake_replication USING btree (warehouse);
CREATE UNIQUE INDEX IF NOT EXISTS lake_root_keys_lake
    ON public.lake_root_keys USING btree (lake);
CREATE UNIQUE INDEX IF NOT EXISTS machine_alerts_machineless
    ON public.machine_alerts USING btree (alertname, rule_name) WHERE (machine_id IS NULL);
CREATE UNIQUE INDEX IF NOT EXISTS machines_live_name
    ON public.machines USING btree (name) WHERE (state <> 'retired'::text);
CREATE INDEX IF NOT EXISTS audit_chain_checks_checked_at
    ON public.audit_chain_checks USING btree (checked_at DESC);
