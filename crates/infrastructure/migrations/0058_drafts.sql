-- Form drafts (2026-12-21): what a person was typing in a form and had not
-- saved, kept by the server so it survives the session's end. One draft per
-- person and form key, kept 24 hours after its last save; the person's own
-- only, gone at an explicit sign-out and with the account. The API caps a
-- draft at 256 KiB; the column check is only a backstop (jsonb may be larger
-- than its text).
--
-- UNLOGGED: drafts are throwaway and saved every few seconds while someone
-- types, so they skip the write-ahead log; after a crash PostgreSQL empties
-- the table, which only loses unsaved typing. pg_dump (the agent's backups
-- and its PostgreSQL major move) still carries the rows.
CREATE UNLOGGED TABLE IF NOT EXISTS public.drafts (
    account_id uuid NOT NULL REFERENCES public.admin_users(id) ON DELETE CASCADE,
    key text NOT NULL CHECK (key ~ '^[A-Za-z0-9._:~-]{1,200}$'),
    body jsonb NOT NULL CHECK (pg_column_size(body) <= 1048576),
    updated_at timestamp with time zone NOT NULL DEFAULT now(),
    expires_at timestamp with time zone NOT NULL,
    PRIMARY KEY (account_id, key)
);

CREATE INDEX IF NOT EXISTS drafts_expires_at_idx ON public.drafts (expires_at);
