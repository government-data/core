-- contract: v1.5.0 no longer uses it
-- The global secrets (Settings → Secrets, `/secrets`, `admin:ManageSecrets`)
-- are removed: nothing read them, and no version from v1.5.0 on reads or
-- writes the table. Its policy, index and constraints go with it.
DROP TABLE IF EXISTS public.secrets;
