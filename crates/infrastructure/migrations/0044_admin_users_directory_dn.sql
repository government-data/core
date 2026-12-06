-- A directory account's own DN (LDAP / AD), written at every sign-in, so
-- its open sessions can be checked against the directory again: someone
-- removed, disabled or out of every mapped group is signed out, and a role
-- that changed is applied, without waiting for the next sign-in. NULL for
-- local accounts and for directory accounts not signed in since.
ALTER TABLE admin_users ADD COLUMN directory_dn text;
