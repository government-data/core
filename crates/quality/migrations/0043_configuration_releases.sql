-- An entity's configuration releases (core decision 0096, quality-sdk
-- decision 0024): each release the update agent hands the catalog, by
-- version, with where it came from (repository, tag, commit, the archive's
-- SHA-256), who applied it on the machine, and where it is: a draft
-- waiting for a steward, applied on `main`, refused, superseded or
-- discarded. Its conflicts are the files changed both here and by the
-- release, by name; the texts stay in the catalog. Names, versions and
-- classes only: never a rule's text or a value of data. Only added.
CREATE TABLE quality.configuration_releases (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    version text NOT NULL,
    sha256 text NOT NULL,
    repository text NOT NULL,
    source_tag text NOT NULL,
    source_commit text NOT NULL,
    operator text NOT NULL,
    state text NOT NULL CHECK (state IN
        ('pending_approval', 'applied', 'refused', 'superseded', 'discarded', 'restored')),
    datasets text[] NOT NULL DEFAULT '{}',
    conflicts jsonb NOT NULL DEFAULT '[]',
    reason text,
    upstream_commit text,
    main_commit text,
    dashboards jsonb,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    decided_at timestamp with time zone,
    decided_by text,
    PRIMARY KEY (tenant_id, version)
);

ALTER TABLE quality.configuration_releases ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.configuration_releases FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.configuration_releases
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());

-- The compile check of `main` after each platform update (decision 0096):
-- the version it ran with and the files, rules and reason classes that no
-- longer compile.
CREATE TABLE quality.configuration_checks (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    platform_version text NOT NULL,
    main_commit text,
    problems jsonb NOT NULL DEFAULT '[]',
    checked_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (tenant_id, platform_version)
);

ALTER TABLE quality.configuration_checks ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.configuration_checks FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.configuration_checks
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());
