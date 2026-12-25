-- The platform's notifications (decision 0113, 2026-12-24): what a person
-- sees in the shell's bell. One row per producer's key (`core:update:1.4.2`,
-- `quality:cut:<id>`): an operation in progress is one row that advances.
-- `seq` grows with every change (the live stream's event id, so a browser
-- that reconnects gets what it missed). Who sees a row is a permission
-- (`audience_*`), evaluated when it is delivered, never a list of people.
-- Texts in both of the platform's languages. Finished rows (and removed
-- ones, kept so streams can tell) are deleted 3 days after their last
-- change by the daily retention; `running` rows never by age.
CREATE SEQUENCE IF NOT EXISTS public.notifications_seq;

CREATE TABLE IF NOT EXISTS public.notifications (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    key text NOT NULL UNIQUE
        CHECK (key ~ '^[a-z0-9-]+:[A-Za-z0-9._:~-]+$' AND length(key) <= 200),
    producer text NOT NULL CHECK (key LIKE producer || ':%'),
    seq bigint NOT NULL DEFAULT nextval('public.notifications_seq'),
    state text NOT NULL CHECK (state IN ('running', 'done', 'failed', 'notice')),
    title_es text NOT NULL,
    title_en text NOT NULL,
    detail_es text,
    detail_en text,
    stage_es text,
    stage_en text,
    step integer,
    steps integer,
    link text CHECK (link IS NULL OR (link LIKE '/%' AND link NOT LIKE '//%')),
    -- `admin` (the role), or whoever may do `audience_action` on
    -- `audience_resource`.
    audience_kind text NOT NULL CHECK (audience_kind IN ('admin', 'permission')),
    audience_action text,
    audience_resource text,
    created_at timestamp with time zone NOT NULL DEFAULT now(),
    updated_at timestamp with time zone NOT NULL DEFAULT now(),
    state_changed_at timestamp with time zone NOT NULL DEFAULT now(),
    removed_at timestamp with time zone,
    CONSTRAINT notifications_audience_whole CHECK (
        (audience_kind = 'admin' AND audience_action IS NULL AND audience_resource IS NULL)
        OR (audience_kind = 'permission' AND audience_action IS NOT NULL
            AND audience_resource IS NOT NULL)
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS notifications_seq_idx ON public.notifications (seq);
CREATE INDEX IF NOT EXISTS notifications_updated_at_idx ON public.notifications (updated_at);

-- What each person did with a notification: read (the unread count) or
-- dismissed (hidden). A change of the notification's state after either
-- makes it unread and shown again.
CREATE TABLE IF NOT EXISTS public.notification_reads (
    notification_id uuid NOT NULL REFERENCES public.notifications(id) ON DELETE CASCADE,
    account_id uuid NOT NULL REFERENCES public.admin_users(id) ON DELETE CASCADE,
    read_at timestamp with time zone,
    dismissed_at timestamp with time zone,
    PRIMARY KEY (notification_id, account_id)
);

CREATE INDEX IF NOT EXISTS notification_reads_account_idx
    ON public.notification_reads (account_id);
