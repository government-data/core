-- Service accounts at a module's gate (quality decision 0114, point 4): an
-- entity's ETL lands files with a service account's token. Its owner, or
-- whoever holds admin:ManagePolicies, may disable it (its token refused
-- until enabled again, kept with its policies) and give it a new token
-- (the old one refused at once). `disabled_at` set: refused; `rotated_at`:
-- when its token was last replaced, shown in Settings.
-- An expansion: two nullable columns.
ALTER TABLE public.service_accounts
    ADD COLUMN disabled_at timestamp with time zone,
    ADD COLUMN rotated_at timestamp with time zone;
