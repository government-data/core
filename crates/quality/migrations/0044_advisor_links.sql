-- The link of a person to an advisor code (decision 0098, rulings 1 and 4).
-- `advisors` is the advisors' directory as the last evaluated cut of the
-- advisors' dataset gave it: each code with its e-mail (trimmed, lower
-- case), office and state, replaced at each evaluate; it is never shown,
-- only matched against the people's e-mails. `person_advisors` is each
-- person's link: by `email` (kept by that match, at each evaluate and at
-- sign-in) or by `admin` (an administrator's override, which the match
-- leaves alone; its advisor may be NULL: linked to none). Each change is
-- audited. `supervisor_offices` are the offices an administrator assigns
-- to an office supervisor. Only added.
CREATE TABLE quality.advisors (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    code text NOT NULL,
    email text,
    office text,
    active boolean,
    run text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (tenant_id, code)
);

CREATE INDEX advisors_email ON quality.advisors (tenant_id, email);

ALTER TABLE quality.advisors ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.advisors FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.advisors
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());

CREATE TABLE quality.person_advisors (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    account text NOT NULL,
    advisor text,
    source text NOT NULL CHECK (source IN ('email', 'admin')),
    CHECK (source = 'admin' OR advisor IS NOT NULL),
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (tenant_id, account)
);

ALTER TABLE quality.person_advisors ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.person_advisors FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.person_advisors
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());

CREATE TABLE quality.supervisor_offices (
    tenant_id uuid DEFAULT public.current_tenant() NOT NULL,
    account text NOT NULL,
    office text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (tenant_id, account, office)
);

ALTER TABLE quality.supervisor_offices ENABLE ROW LEVEL SECURITY;
ALTER TABLE quality.supervisor_offices FORCE ROW LEVEL SECURITY;
CREATE POLICY isolation ON quality.supervisor_offices
    USING (tenant_id = public.current_tenant())
    WITH CHECK (tenant_id = public.current_tenant());
