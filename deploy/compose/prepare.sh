#!/bin/sh
# Service « prepare » de deploy/compose/compose.yaml : au premier démarrage, la clé du coffre et config.yaml ; à chaque
# démarrage, à qui sont les volumes. Rien de ce qui existe n'est remplacé.
set -eu
umask 077

chown 10001:10001 /data /keys
chown 10005:10005 /gate
chmod 0700 /data /keys /gate
if [ ! -s /keys/vault.key ]; then
    # Une base déjà là sans sa clé : une clé neuve rendrait ses secrets illisibles pour de bon.
    if [ -n "$(find /data -maxdepth 1 -name '*.db' | head -1)" ]; then
        echo "neo-compose-prepare: /keys/vault.key manque alors que /data a déjà une base : restaurez le volume « keys »" >&2
        exit 1
    fi
    head -c 32 /dev/urandom | base64 >/keys/vault.key
fi
chown 10001:10001 /keys/vault.key
if [ ! -e /data/config.yaml ]; then
    cp /usr/local/share/neo/compose/config.seed.yaml /data/config.yaml
    chown 10001:10001 /data/config.yaml
fi
