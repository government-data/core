# Quality Data

Data quality for organisations: its own ETLs, rule catalogs and scheduled
quality pipelines with their notices, on a platform with tenants and single
sign-on. The quality core is being built.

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
