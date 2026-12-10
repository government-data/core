-- A machine's certificates that start before a moment, revoked (sdk
-- decision 0034, third amendment of 2026-12-10): when the installer signs
-- a machine again on the spot (a master restored from its copy signs its
-- machine and its agent again), every earlier certificate of it is
-- revoked, also one these records never knew (a renewal between the copy
-- that was restored and the loss). The gates that check certificates
-- without the core get it from the node agents and refuse a client
-- certificate `O=qd, OU=<role>, CN=<machine_name>` whose notBefore is
-- earlier than `before`; the new one starts at `before`. One row per
-- machine, its latest moment; listed while such a certificate may live (a
-- year and a day: the longest term is a year).
CREATE TABLE public.revoked_before (
    role text NOT NULL,
    machine_name text NOT NULL,
    before timestamp with time zone NOT NULL,
    reason text NOT NULL CHECK (reason IN ('replaced')),
    recorded_at timestamp with time zone NOT NULL DEFAULT now(),
    PRIMARY KEY (role, machine_name)
);
