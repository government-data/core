-- Certificates of the installation's CA that must no longer pass (sdk
-- decision 0034, amendment of 2026-12-10): one the installer replaced on
-- the spot while it was still a machine's (a master restored from its
-- copy signs its machine and its agent again), or one a restore named (the
-- lost master's agent certificate, which the recovery kit carries). The
-- core refuses any serial that is not a machine's in use or next; this
-- list is for the gates that check certificates without the core (the
-- lake's backups path), which the node agents keep it on. A row is listed
-- until its certificate ends (`not_after`), for ever when that is not known.
CREATE TABLE public.revoked_certificates (
    serial text PRIMARY KEY CHECK (serial ~ '^[0-9a-f]{2,64}$'),
    machine_name text NOT NULL,
    role text NOT NULL,
    not_after timestamp with time zone,
    reason text NOT NULL CHECK (reason IN ('replaced', 'restored')),
    revoked_at timestamp with time zone NOT NULL DEFAULT now()
);

CREATE INDEX revoked_certificates_not_after ON public.revoked_certificates (not_after);
