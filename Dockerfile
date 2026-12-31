# syntax=docker/dockerfile:1.7
#
# Image de neo : le serveur (avec l'interface web), la CLI `neo` et le démon d'outils.
#
#   docker build -t neo:dev .            # scripts/docker-build.sh fait pareil, avec la version en étiquette
#   helm install neo deploy/helm/neo -f values.yaml   # voir docs/installation/README.md
#
# Trois étages : l'interface (Node), les binaires (Rust, même version que rust-toolchain.toml), puis une image
# Debian mince qui ne garde que le résultat. Le serveur écoute en LOOPBACK (`server.listen`) et lit l'identité de la
# personne dans l'en-tête que `tailscale serve` pose : dans Kubernetes, `tailscale` tourne donc dans le MÊME pod
# (deploy/helm/neo) ; il n'y a aucun port à publier.

ARG RUST_VERSION=1.94.1
ARG NODE_VERSION=20
# uv (et uvx) : l'image les embarque pour les serveurs MCP stdio lancés par `uvx` (voir docs/installation/kubernetes-mcp.md).
ARG UV_VERSION=0.5.11

# --- Interface web : export statique (web/out), servi par neo-server. ---
FROM node:${NODE_VERSION}-bookworm-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci
COPY web/ ./
RUN npm run build

# --- Binaires. glibc 2.36 (bookworm), comme l'image d'exécution ; SQLite est compilé avec (`bundled`). ---
FROM rust:${RUST_VERSION}-bookworm AS build
# Le fichier rust-toolchain.toml réclame rustfmt et clippy : inutiles ici, et il faudrait les télécharger.
ARG RUST_VERSION
# Peu de mémoire (8 Go et moins) : `--build-arg CARGO_BUILD_JOBS=1`, sinon rustc peut être tué faute de place.
ARG CARGO_BUILD_JOBS
ENV RUSTUP_TOOLCHAIN=${RUST_VERSION} CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
# crates/cli/src/update.rs embarque deploy/get.sh (include_str!).
COPY deploy/get.sh ./deploy/get.sh
# Raccourcit la sortie des commandes de l'agent ; version et somme de contrôle dans le script.
COPY deploy/rtk ./deploy/rtk
RUN deploy/rtk/fetch.sh "linux-$(uname -m)" /out-rtk
# Hors release : la version à afficher (scripts/build-version.sh), que rien ne permet de calculer ici, sans .git.
ARG NEO_BUILD_VERSION=
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    NEO_BUILD_VERSION="$NEO_BUILD_VERSION" cargo build --release --locked \
      -p neo-server -p neo-cli -p neo-tools -p neo-gate \
      --bin neo-server --bin neo --bin neo-toolrunner --bin neo-link --bin neo-gate \
 && mkdir -p /out \
 && cp target/release/neo-server target/release/neo target/release/neo-toolrunner target/release/neo-link target/release/neo-gate /out/

# --- Sources de node/npm/npx et de uv/uvx pour l'image d'exécution (même glibc que l'image d'exécution). ---
FROM node:${NODE_VERSION}-bookworm-slim AS node-runtime
FROM ghcr.io/astral-sh/uv:${UV_VERSION} AS uv-runtime

# --- Les binaires et l'interface seuls, pour le kit Docker Sandboxes (scripts/docker-sandbox.sh, docs/installation/docker-sandboxes.md). ---
FROM scratch AS binaries
COPY --from=build /out/ /bin/
COPY --from=web /src/web/out /web
COPY --from=build /out-rtk/ /rtk/
COPY deploy/docker/tools-entrypoint.sh /libexec/neo-tools-entrypoint

# --- Exécution. ---
FROM debian:bookworm-slim AS runtime
# ca-certificates : les appels HTTPS vers les fournisseurs de modèles ; git : l'installation de plugins ; curl : les
# sondes du pod (le serveur n'écoute qu'en loopback : un `httpGet` du kubelet ne l'atteindrait pas) ; python3 :
# l'outil execute_code du conteneur « tools » ; iptables : le garde réseau des serveurs MCP (composants optionnels, inutilisés sans eux) ;
# tesseract et poppler-utils : la lecture des PDF scannés.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git python3 iptables \
    tesseract-ocr tesseract-ocr-fra poppler-utils \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 neo \
 && useradd --system --uid 10001 --gid 10001 --home-dir /data --shell /usr/sbin/nologin neo \
 && install -d -o neo -g neo -m 0700 /data
# node, npm et npx ; uv et uvx : les serveurs MCP stdio se lancent le plus souvent par `npx -y paquet` ou `uvx paquet`.
COPY --from=node-runtime /usr/local/bin/node /usr/local/bin/node
COPY --from=node-runtime /usr/local/lib/node_modules /usr/local/lib/node_modules
COPY --from=uv-runtime /uv /uvx /usr/local/bin/
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
 && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx \
 && node --version && npm --version && npx --version && uv --version && uvx --version
COPY --from=build /out/neo-server /out/neo /out/neo-toolrunner /out/neo-link /out/neo-gate /usr/local/bin/
COPY --from=build /out-rtk/ /usr/local/libexec/neo/rtk/
COPY LICENSE NOTICE /usr/share/licenses/neo/
COPY deploy/docker/tools-entrypoint.sh /usr/local/bin/neo-tools-entrypoint
COPY deploy/docker/net-guard.sh /usr/local/bin/neo-net-guard
# L'installation docker compose (deploy/compose, docs/installation/docker-compose.md) : la page de connexion est neo-gate, au-dessus.
COPY deploy/compose/prepare.sh /usr/local/bin/neo-compose-prepare
COPY deploy/compose/config.seed.yaml /usr/local/share/neo/compose/config.seed.yaml
COPY --from=web /src/web/out /usr/local/share/neo/web
# `neo update` et le serveur disent alors de mettre l'image à jour (deploy/get.sh, updater.rs).
RUN echo docker > /usr/local/share/neo/install-kind
ENV NEO_HOME=/data \
    NEO_WEB_DIR=/usr/local/share/neo/web
USER 10001:10001
WORKDIR /data
VOLUME ["/data"]
# Pas d'EXPOSE : le serveur écoute sur 127.0.0.1:9119 seulement (config.yaml, `server.listen`).
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/neo-server"]
