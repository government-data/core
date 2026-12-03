-- Campaigns (decision 0098, point 8 and rulings 5 to 7). A campaign
-- selects rules, datasets and advisors for a window, with a goal and a
-- schedule; it is a draft until a steward approves it, and then only
-- notifies: it never changes a rule or an evaluation. Only added.
--
-- `campaigns`: the definition, its scopes and schedule as JSON (the
-- module checks them), its state and who made and approved it.
CREATE TABLE quality.campaigns (
    id uuid PRIMARY KEY,
    name text NOT NULL,
    datasets text[] NOT NULL,
    rules jsonb NOT NULL,
    advisors jsonb NOT NULL,
    starts_on date NOT NULL,
    ends_on date NOT NULL,
    goal jsonb NOT NULL,
    schedule jsonb NOT NULL,
    state text NOT NULL DEFAULT 'draft' CHECK (state IN ('draft', 'approved')),
    created_by text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_by text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    approved_by text,
    approved_at timestamp with time zone,
    CHECK (ends_on >= starts_on),
    CHECK (state = 'draft' OR approved_at IS NOT NULL)
);

CREATE UNIQUE INDEX campaigns_name ON quality.campaigns (lower(name));

-- `campaign_sends`: each occasion a campaign notified on (its start, a
-- scheduled digest, a cut, the reminder), once per key.
CREATE TABLE quality.campaign_sends (
    campaign uuid NOT NULL REFERENCES quality.campaigns (id) ON DELETE CASCADE,
    key text NOT NULL,
    occasion text NOT NULL CHECK (occasion IN ('start', 'scheduled', 'cut', 'reminder')),
    queued_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (campaign, key)
);

-- `campaign_deliveries`: per send and advisor, the e-mail's state:
-- queued, sent, bounced (refused by the mail server), failed, or
-- not_notified (no linked e-mail, an inactive advisor). Never the
-- address: it is read from the directory when the mail leaves.
CREATE TABLE quality.campaign_deliveries (
    campaign uuid NOT NULL,
    key text NOT NULL,
    advisor text NOT NULL,
    state text NOT NULL
        CHECK (state IN ('queued', 'sent', 'bounced', 'failed', 'not_notified')),
    reason text,
    attempts integer DEFAULT 0 NOT NULL,
    next_try timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (campaign, key, advisor),
    FOREIGN KEY (campaign, key) REFERENCES quality.campaign_sends (campaign, key)
        ON DELETE CASCADE
);

CREATE INDEX campaign_deliveries_due ON quality.campaign_deliveries (next_try)
    WHERE state = 'queued';

-- `campaign_progress`: each advisor's numbers in a campaign, per dataset,
-- at the dataset's latest evaluated cut, as evaluate hands them over
-- (aggregates only, the same rows as gold's `chart_campaign_progress`).
CREATE TABLE quality.campaign_progress (
    campaign uuid NOT NULL REFERENCES quality.campaigns (id) ON DELETE CASCADE,
    dataset text NOT NULL,
    advisor text NOT NULL,
    cut date NOT NULL,
    run text NOT NULL,
    clients bigint NOT NULL,
    icd double precision,
    open_at_start bigint NOT NULL,
    closed bigint NOT NULL,
    open bigint NOT NULL,
    overdue bigint NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (campaign, dataset, advisor)
);

-- `campaign_invitations`: the accounts a campaign's approval invited
-- (ruling 7), by advisor. Whether one is still pending is the account's
-- own state, asked when each e-mail leaves.
CREATE TABLE quality.campaign_invitations (
    campaign uuid NOT NULL REFERENCES quality.campaigns (id) ON DELETE CASCADE,
    advisor text NOT NULL,
    account text NOT NULL,
    invited_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (campaign, advisor)
);
