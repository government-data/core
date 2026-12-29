-- An "all of" audience (2026-12-28, quality's same-engine notice): a
-- notification that names two subjects (two sources on one engine) is for
-- whoever may do every permission it names, not one of them. The first
-- stays in `audience_action`/`audience_resource` (kind `permission`); the
-- others are a JSON array of `{"action", "resource"}` here (at most 7, so
-- at most 8 in all). NULL: a plain permission (every row before this).
ALTER TABLE public.notifications
    ADD COLUMN IF NOT EXISTS audience_also jsonb
        CHECK (audience_also IS NULL
            OR (jsonb_typeof(audience_also) = 'array'
                AND jsonb_array_length(audience_also) BETWEEN 1 AND 7));
