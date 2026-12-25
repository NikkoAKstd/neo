# syntax=docker/dockerfile:1.7
# Le système de fichiers du kit Neo. `files/` vient de scripts/docker-sandbox.sh (étage `binaries` du Dockerfile racine).
# Le kit publié (scripts/docker-sandbox-publish.sh) est construit pour deux architectures à la fois : `MULTIARCH=1`, et
# `files/amd64/`, `files/arm64/`.
FROM node:20-bookworm-slim AS node
FROM ghcr.io/astral-sh/uv:0.5.11 AS uv
FROM quay.io/oauth2-proxy/oauth2-proxy:v7.12.0 AS oauth2-proxy

FROM debian:bookworm-slim
ARG TARGETARCH
ARG MULTIARCH
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git jq openssl procps python3 ripgrep sudo \
 && rm -rf /var/lib/apt/lists/*
# agent (1000) : le compte que `sbx` attend, celui des terminaux. neo (10001) : le serveur et ses données. neo-tools
# (10002) : les commandes de l'agent. Aucun des trois ne lit les fichiers des autres.
RUN groupadd --gid 1000 agent \
 && useradd --uid 1000 --gid 1000 --create-home --shell /bin/bash agent \
 && groupadd --system --gid 10001 neo \
 && useradd --system --uid 10001 --gid 10001 --home-dir /var/lib/neo/data --shell /usr/sbin/nologin neo \
 && useradd --system --uid 10002 --gid 10001 --home-dir /var/lib/neo-tools --shell /usr/sbin/nologin neo-tools \
 && install -d -o agent -g agent /home/agent/workspace \
 && install -o agent -g agent -m 0644 /dev/null /etc/sandbox-persistent.sh \
 && echo '. /etc/sandbox-persistent.sh' > /etc/profile.d/sandbox-persistent.sh
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
 && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx
COPY --from=uv /uv /uvx /usr/local/bin/
COPY --from=oauth2-proxy /bin/oauth2-proxy /usr/local/bin/oauth2-proxy
COPY --chmod=0755 files/${MULTIARCH:+$TARGETARCH}/bin/neo-server files/${MULTIARCH:+$TARGETARCH}/bin/neo-toolrunner /usr/local/bin/
COPY --chmod=0755 files/${MULTIARCH:+$TARGETARCH}/bin/neo /usr/local/libexec/neo/neo
COPY files/${MULTIARCH:+$TARGETARCH}/web /usr/local/share/neo/web
COPY files/${MULTIARCH:+$TARGETARCH}/rtk /usr/local/libexec/neo/rtk
COPY --chmod=0755 rootfs/bin/ files/${MULTIARCH:+$TARGETARCH}/libexec/neo-tools-entrypoint /usr/local/bin/
COPY --chmod=0755 rootfs/libexec/ /usr/local/libexec/neo/
COPY rootfs/share/ /usr/local/share/neo-sandbox/
COPY --chmod=0440 rootfs/sudoers /etc/sudoers.d/neo
RUN visudo -cq
# `neo update` et le serveur disent alors de reconstruire le kit (deploy/get.sh, updater.rs).
RUN echo docker-sandbox > /usr/local/share/neo/install-kind
ENV HOME=/home/agent BASH_ENV=/etc/sandbox-persistent.sh SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
USER agent
WORKDIR /home/agent/workspace
ENTRYPOINT ["/usr/local/bin/neo"]
CMD []
