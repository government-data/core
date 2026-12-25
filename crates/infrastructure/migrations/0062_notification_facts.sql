-- A notification's facts (decision 0113, 2026-12-24): what the bell lists
-- when a notification is opened, so it informs without leaving the page
-- ("Desde la versión: 1.4.1"). A JSON array of at most 12
-- `{"label": {"es", "en"}, "value"}` (checked by the API: label ≤ 60, value
-- ≤ 300, plain text). NULL: none (every row written before this).
ALTER TABLE public.notifications
    ADD COLUMN IF NOT EXISTS facts jsonb
        CHECK (facts IS NULL
            OR (jsonb_typeof(facts) = 'array' AND jsonb_array_length(facts) <= 12));
