-- contract: v0.1.0 no longer uses it
-- The lakes' pasted admin keys and their pools (decision 0078, amendment of
-- 2026-12-01) are removed: each lake's adapter makes its own admin user from
-- the lake's root keys (lake_root_keys stays), and lake-rustfs runs one node
-- per role. No version from v0.1.0 on reads or writes either table. Their
-- policies, indexes and constraints go with them.
DROP TABLE IF EXISTS public.lake_admin_keys;
DROP TABLE IF EXISTS public.lake_pools;
