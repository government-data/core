-- A machine's certificate before its renewal, still accepted for a few
-- minutes after the renewed one was first presented (decision 0066, point
-- 14, amended 2026-12-11): the services of a machine take a renewed
-- certificate at different moments (the master's modules get the copy at
-- the agent's next round, a lake proxy reads it at its next look), and the
-- first one presenting it promotes it. Without this the others were
-- refused until they read it (lake reads failing, Mimir's uploads 401).
-- One row per machine; replaced at each promotion, removed when the
-- machine is signed again on the spot (a replaced or restored machine:
-- its old certificates must not pass).
CREATE TABLE public.machine_previous_certificates (
    machine_id uuid PRIMARY KEY REFERENCES public.machines(id) ON DELETE CASCADE,
    serial text NOT NULL,
    until timestamp with time zone NOT NULL
);
