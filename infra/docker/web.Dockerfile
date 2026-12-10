# Frontend image (bead authapp-3cb595): build the SPA with Vite, then serve the
# static output from an unprivileged nginx.
#
# Build context is the repo root (see infra/traefik/docker-compose.yml):
#   docker build -f infra/docker/web.Dockerfile -t data-quality-web .
#
# The runtime is `nginxinc/nginx-unprivileged`: nginx running as a non-root user
# (uid 101), which listens on 8080 rather than 80 — a non-root process cannot
# bind a privileged port. The edge (Traefik) forwards to that port; the SPA
# fallback lives in infra/web/nginx.conf.

FROM node:22-slim@sha256:bb1bfa8eeb0ecbb463fc52f1b689d147b73f53cc57ab6cf0d22eb27504e27070 AS build
RUN corepack enable
WORKDIR /app
# Copy the whole workspace and install from the frozen lockfile, then build
# every package (the web app and the feature/library packages it depends on).
COPY . .
RUN pnpm install --frozen-lockfile
# The release's version and commit (empty in development): the UI shows them
# at the foot of the menu for debugging.
ARG APP_VERSION=""
ARG APP_COMMIT=""
ENV APP_VERSION=$APP_VERSION APP_COMMIT=$APP_COMMIT
RUN pnpm run build

FROM nginxinc/nginx-unprivileged:1.31-alpine@sha256:b5047b9b76845eac124358373c6852377c52e4b05834a47647e955dd91cb8f1e AS runtime
# nginx's mainline line, as the docs module's image: 1.28 is out of support
# and the stable 1.30 image still carries an nginx with CRITICAL fixes only in
# a later release (Trivy, sdk decision 0031). Alpine's packages with fixes the
# base has not taken yet (brotli-libs; libssl3/libcrypto3 when found): the
# system upgraded within the base's Alpine release, as root, then back to the
# image's non-root user (nginx.org's nginx stays the base's).
USER root
RUN apk upgrade --no-cache
USER 101
# Our server block (SPA fallback, asset caching) replaces the image default.
# `--chown=nginx` so the non-root nginx user (uid 101) can read the files it is
# copied — a root-owned copy trips a "Permission denied" at startup.
COPY --chown=nginx:nginx infra/web/nginx.conf /etc/nginx/conf.d/default.conf
COPY --chown=nginx:nginx --from=build /app/apps/web/dist /usr/share/nginx/html
EXPOSE 8080
