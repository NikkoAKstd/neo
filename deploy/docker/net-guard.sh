#!/bin/sh
# initContainer « net-guard » du composant MCP (deploy/kubernetes/components/mcp, docs/installation/kubernetes-options.md).
#
# Les serveurs MCP stdio tournent sous l'uid GUARD_UID, dans le MÊME réseau que le serveur : sans garde, l'un d'eux pourrait
# joindre 127.0.0.1:9119 en se faisant passer pour n'importe quel utilisateur (le serveur croit l'identité que lui transmet le
# proxy voisin), ou joindre l'API du cluster, les autres services et les métadonnées du fournisseur. Sur un VPS, l'unité
# systemd le refuse par `IPAddressDeny=` ; ici ce sont des règles du pare-feu du pod, posées une fois au démarrage (le réseau
# du pod survit aux redémarrages des conteneurs) et valables pour tous les conteneurs : elles ne visent que cet uid.
# Internet reste ouvert (les serveurs MCP appellent leurs API), ainsi que les résolveurs DNS du pod.
#
# Échoue (le pod reste en Init) si les règles ne peuvent pas être posées : jamais de serveur MCP sans garde.
set -eu

GUARD_UID="${GUARD_UID:-10003}"
CHAIN=NEO-MCP-GUARD

# Les réseaux refusés (RFC 1918, loopback, lien local, CGNAT, métadonnées 169.254.169.254, `0.0.0.0` qui mène au loopback).
V4="0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.168.0.0/16"
V6="::/128 ::1/128 fc00::/7 fe80::/10"

guard() { # guard <iptables|ip6tables> <réseaux...>
    ipt="$1"
    shift
    nets="$*"
    "$ipt" -w -N "$CHAIN" 2>/dev/null || "$ipt" -w -F "$CHAIN"
    # Les résolveurs du pod (/etc/resolv.conf) restent joignables, même s'ils sont dans un réseau refusé (kube-dns : 10.x).
    for ns in $(awk '$1 == "nameserver" {print $2}' /etc/resolv.conf); do
        case "$ns" in
            *:*) [ "$ipt" = ip6tables ] || continue ;; # une adresse IPv6 : règle de l'autre famille
            *) [ "$ipt" = iptables ] || continue ;;
        esac
        for proto in udp tcp; do
            "$ipt" -w -A "$CHAIN" -d "$ns" -p "$proto" --dport 53 -j RETURN
        done
    done
    for net in $nets; do
        "$ipt" -w -A "$CHAIN" -d "$net" -j REJECT
    done
    "$ipt" -w -C OUTPUT -m owner --uid-owner "$GUARD_UID" -j "$CHAIN" 2>/dev/null ||
        "$ipt" -w -I OUTPUT 1 -m owner --uid-owner "$GUARD_UID" -j "$CHAIN"
}

guard iptables $V4
echo "net-guard: IPv4 : l'uid $GUARD_UID n'atteint ni le loopback ni les réseaux privés"
if ip6tables -w -L -n >/dev/null 2>&1; then
    guard ip6tables $V6
    echo "net-guard: IPv6 : même règle"
else
    echo "net-guard: pas de pare-feu IPv6 sur ce nœud : seul IPv4 est filtré" >&2
fi
