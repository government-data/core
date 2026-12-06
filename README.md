# Government Data — core

The platform every Government Data module runs on: sign-in and the OIDC
provider, users, groups and IAM, settings (mail, LDAP, OAuth, time zone),
the audit log, the installation's machines and their CA, the lake's issuer
and grants, the modules' installation and updates (with quality-sdk's
agent), their events, and the web shell that opens each module in its
frame. It is the module `core`, which every other module requires.

Data quality is the `quality` module, in its own repository
([government-data/quality-data](https://github.com/government-data/quality-data)):
the two share no code and meet at run time only.

The user guide is the `docs` module, in its own repository
([government-data/docs](https://github.com/government-data/docs)): an installation
serves it at `/docs`, behind its sign-in, once the module is added.

## Observability in development

Grafana, Loki, Mimir and Alloy are the `observability` module, in its own
repository ([government-data/grafana](https://github.com/government-data/grafana)),
not part of this one: `task dev` starts the core without them, and
Settings → Machines says "metrics not available" until a module provides
`metrics`. To watch a development stack, add the module the way an
installation does (quality-sdk's agent, `module add observability`), or run
its `compose.yml` from a checkout of that repository with the values its
README lists; nothing of it is copied here. Its Alloy scrapes every
container labelled `qd.metrics.port`, so the API's metrics reach it once
the API serves them on that port.
