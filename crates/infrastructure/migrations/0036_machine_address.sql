-- Where each machine last joined or renewed from (ruling 106): the source
-- address of that connection, as Traefik passes it (PROXY protocol). The
-- agents resolve each other's names with it. Empty until the machine's
-- next join or renewal; the master's comes from QD_CORE_ADDRESS.
ALTER TABLE machines ADD COLUMN address text;
