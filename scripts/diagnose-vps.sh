#!/usr/bin/env bash
# Diagnostic du VPS avant l'installation des outils et du démon MCP
# (lecture seule, sauf
# un service transitoire de quelques millisecondes pour tester la délégation
# de cgroup, en root seulement). Affiche une ligne par point :
#   [ok]        la condition est remplie
#   [attention] à regarder, les outils peuvent fonctionner
#   [manque]    les outils ne fonctionneront pas (ou pas isolés) tant que ce n'est pas corrigé
# Code de sortie : 1 s'il y a au moins un [manque], 0 sinon.
#
# Usage : sudo scripts/diagnose-vps.sh   (sans root, certains tests sont sautés)
#
# Variables (tests) : RESOLV_CONF (défaut /etc/resolv.conf) ; NEO_DIAGNOSE_LIB=1
# charge les fonctions sans rien exécuter (scripts/test-diagnose-dns.sh).
set -euo pipefail

missing=0
ok() { printf '[ok]        %s\n' "$*"; }
warn() { printf '[attention] %s\n' "$*"; }
miss() {
    printf '[manque]    %s\n' "$*"
    missing=1
}
section() { printf '\n== %s ==\n' "$*"; }

kernel_at_least() { # MAJ MIN
    local rel maj min
    rel=$(uname -r)
    maj=${rel%%.*}
    min=${rel#*.}
    min=${min%%[!0-9]*}
    [ "$maj" -gt "$1" ] || { [ "$maj" -eq "$1" ] && [ "$min" -ge "$2" ]; }
}

# Plage refusée aux outils par IPAddressDeny= de deploy/neo-tools.service
# (la même liste que l'unité ; scripts/test-diagnose-dns.sh la compare à
# l'unité). Affiche le nom de la plage, rien si l'adresse n'est dans aucune.
denied_range() { # ADRESSE
    local a=${1%%%*}
    a=$(printf '%s' "$a" | tr 'A-F' 'a-f')
    case $a in
        127.* | ::1) echo "127.0.0.0/8 ::1" ;;
        10.*) echo "10.0.0.0/8" ;;
        172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) echo "172.16.0.0/12" ;;
        192.168.*) echo "192.168.0.0/16" ;;
        169.254.*) echo "169.254.0.0/16" ;;
        100.6[4-9].* | 100.[7-9][0-9].* | 100.1[01][0-9].* | 100.12[0-7].*) echo "100.64.0.0/10" ;;
        fd7a:115c:a1e0:*) echo "fd7a:115c:a1e0::/48 (tailnet)" ;;
        f[cd]*:*) echo "fc00::/7" ;;
        fe[89ab]*:*) echo "fe80::/10" ;;
    esac
}

# Un jeton de resolv.conf n'est utilisable que s'il est une adresse IPv4 en
# quatre octets décimaux ou une adresse IPv6 littérale : ni plage (« / »), ni
# nom, ni identifiant de zone (« % »), ni espace.
valid_ip() { # ADRESSE
    local a=$1 o
    case $a in */* | *%* | *" "* | "") return 1 ;; esac
    if [[ $a =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]]; then
        for o in "${BASH_REMATCH[@]:1}"; do
            [[ $o =~ ^(0|[1-9][0-9]{0,2})$ ]] && [ "$o" -le 255 ] || return 1
        done
        return 0
    fi
    [[ $a =~ ^[0-9a-fA-F:]+(\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3})?$ ]] && [[ $a == *:*:* ]]
}

# Que faire d'un résolveur de resolv.conf (une classe) :
#   invalid   pas une adresse littérale : ignoré, jamais écrit dans un drop-in ;
#   loopback  127.0.0.0/8 (hors les deux stubs de systemd-resolved), ::1, adresses
#             IPv4 mappées, 0.0.0.0 : JAMAIS admis (une entrée IPAddressAllow= l'emporte
#             sur IPAddressDeny= : 127.0.0.1 donnerait aux outils le port du serveur,
#             outils T1) ; faire passer le DNS par le stub de systemd-resolved ;
#   stub      127.0.0.53 et 127.0.0.54, déjà admis par l'unité ;
#   auto      100.100.100.100 (MagicDNS), RFC 1918, fc00::/7 hors tailnet : peut
#             être admis par --allow-resolvers ;
#   confirm   tout autre adresse du tailnet (100.64.0.0/10, fd7a:115c:a1e0::/48 :
#             un autre nœud, jamais l'adresse Tailscale du VPS), 169.254.0.0/16
#             (métadonnées du cloud), fe80::/10 : confirmation interactive seulement ;
#   none      hors des plages refusées : rien à faire.
resolver_class() { # ADRESSE
    local a
    valid_ip "$1" || { echo invalid; return 0; }
    a=$(printf '%s' "$1" | tr 'A-F' 'a-f')
    case $a in
        127.0.0.53 | 127.0.0.54) echo stub ;;
        127.* | 0.* | ::1 | :: | 0:0:0:0:0:0:0:1 | ::ffff:* | 0:0:0:0:0:0:ffff:* | ::127.*) echo loopback ;;
        100.100.100.100) echo auto ;;
        10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) echo auto ;;
        fd7a:115c:a1e0:*) echo confirm ;;
        f[cd]*:*) echo auto ;;
        100.6[4-9].* | 100.[7-9][0-9].* | 100.1[01][0-9].* | 100.12[0-7].*) echo confirm ;;
        169.254.* | fe[89ab]*:*) echo confirm ;;
        *) echo none ;;
    esac
}

# Un résolveur déclaré dans /etc/resolv.conf et qui exige une entrée
# IPAddressAllow= : dans une plage refusée, hors des stubs 127.0.0.53/.54 que
# l'unité admet déjà. Affiche l'adresse seule (une par ligne) pour chacun.
resolvers_needing_allow() { # FICHIER resolv.conf
    local ns
    while read -r ns; do
        case $(resolver_class "$ns") in auto | confirm) printf '%s\n' "$ns" ;; esac
    done < <(awk '$1 == "nameserver" {print $2}' "$1" 2>/dev/null)
    return 0
}

# Le /32 (/128) à écrire dans IPAddressAllow=.
allow_entry() { # ADRESSE
    case $1 in *:*) printf '%s/128' "${1%%%*}" ;; *) printf '%s/32' "$1" ;; esac
}

# Serveurs DNS vus par systemd-resolved (information : resolved les joint
# lui-même, hors de l'unité des outils ; ils ne comptent pour les outils que
# si /etc/resolv.conf les liste).
resolvectl_servers() {
    command -v resolvectl >/dev/null 2>&1 || return 0
    resolvectl status 2>/dev/null | awk '
        /DNS Servers:|Current DNS Server:/ { sub(/^[^:]*:[ \t]*/, ""); n = split($0, a, /[ \t]+/); for (i = 1; i <= n; i++) if (a[i] != "") print a[i]; cont = 1; next }
        cont && /^[ \t]+[0-9a-fA-F:.]+[ \t]*$/ { gsub(/[ \t]/, ""); print; next }
        { cont = 0 }' | sort -u
}

isolation_section() {
    local sys=${PROC_SYS:-/proc/sys} allowed uid
    if [ "$(cat "$sys/user/max_user_namespaces" 2>/dev/null)" = 0 ]; then
        miss "user.max_user_namespaces = 0 : le noyau interdit l'isolement, le mode Code ne marche pas"
    elif [ "$(cat "$sys/kernel/unprivileged_userns_clone" 2>/dev/null)" = 0 ]; then
        miss "kernel.unprivileged_userns_clone = 0 : le noyau interdit l'isolement, le mode Code ne marche pas (sysctl -w kernel.unprivileged_userns_clone=1)"
    else
        ok "le noyau permet les espaces de noms utilisateur"
    fi
    if [ "$(cat "$sys/kernel/apparmor_restrict_unprivileged_userns" 2>/dev/null)" = 1 ]; then
        warn "kernel.apparmor_restrict_unprivileged_userns = 1 (Ubuntu 23.10 et suivants) : bride les espaces de noms ; un réseau en allowlist et le navigateur de l'agent peuvent être refusés"
    fi
    if command -v systemctl >/dev/null 2>&1 && systemctl cat neo-tools.service >/dev/null 2>&1; then
        allowed=$(systemctl show -p RestrictNamespaces --value neo-tools.service 2>/dev/null || true)
        case " $allowed " in
            " no " | *" net "*" user "* | *" user "*" net "*) ok "neo-tools.service permet l'isolement (RestrictNamespaces=$allowed)" ;;
            *) miss "neo-tools.service l'interdit (RestrictNamespaces=$allowed) : sudo ./install.sh update --tools-namespaces allow" ;;
        esac
    fi
    uid=$(id -u neo-tools 2>/dev/null || true)
    if [ -n "$uid" ] && [ "$(id -u)" = 0 ] && command -v unshare >/dev/null 2>&1 && command -v runuser >/dev/null 2>&1; then
        if runuser -u neo-tools -- unshare --user --net true 2>/dev/null; then
            ok "neo-tools crée un espace de noms sans réseau (hors de l'unité)"
        else
            miss "neo-tools ne peut pas créer d'espace de noms sans réseau, même hors de l'unité : noyau, conteneur ou AppArmor"
        fi
    fi
}

dns_section() {
    local rc=${RESOLV_CONF:-/etc/resolv.conf} ns r need=""
    if [ -r "$rc" ]; then
        local ns_list
        ns_list=$(awk '$1 == "nameserver" {print $2}' "$rc")
        if [ -z "$ns_list" ]; then
            miss "$rc ne déclare aucun nameserver : les outils n'auront pas de DNS"
        fi
        for ns in $ns_list; do
            r=$(denied_range "$ns")
            case $(resolver_class "$ns") in
                stub)
                    ok "résolveur $ns (systemd-resolved) : couvert par IPAddressAllow= par défaut" ;;
                invalid)
                    miss "résolveur « $ns » : pas une adresse IP littérale, ignoré (jamais écrit dans un drop-in)" ;;
                loopback)
                    miss "résolveur $ns : adresse de bouclage (ou ambiguë) autre que les stubs de systemd-resolved : refusée aux outils et JAMAIS à admettre (IPAddressAllow= l'emporterait et donnerait aux outils le port du serveur, outils T1) ; faire passer le DNS par systemd-resolved (stub 127.0.0.53)" ;;
                auto)
                    if [ "$ns" = 100.100.100.100 ]; then
                        warn "résolveur $ns (Tailscale MagicDNS) : dans $r, NON couvert par défaut ; l'ouvrir est un choix (voir le bloc ci-dessous)"
                    else
                        miss "résolveur $ns : dans la plage refusée $r (IPAddressDeny=) : les outils n'ont pas de DNS tant qu'il n'est pas admis (voir le bloc ci-dessous) ou remplacé"
                    fi
                    need="$need $ns" ;;
                confirm)
                    miss "résolveur $ns : dans $r (tailnet autre que MagicDNS, lien local ou métadonnées) : refusé aux outils ; l'admettre exige une confirmation interactive de l'opérateur, jamais une option (voir le bloc ci-dessous) ; préférer le stub systemd-resolved"
                    need="$need $ns" ;;
                *)
                    ok "résolveur $ns : hors des plages refusées, joignable par les outils" ;;
            esac
        done
    else
        warn "$rc illisible : DNS des outils non diagnostiqué"
    fi
    local s
    for s in $(resolvectl_servers); do
        r=$(denied_range "$s")
        if [ -n "$r" ]; then
            printf '[info]      systemd-resolved interroge %s (dans %s) : il le joint lui-même, hors de l'"'"'unité des outils ; sans effet tant que /etc/resolv.conf pointe sur son stub\n' "$s" "$r"
        else
            printf '[info]      systemd-resolved interroge %s\n' "$s"
        fi
    done
    if [ -n "$need" ]; then
        echo
        echo "  Pour admettre ce(s) résolveur(s) aux outils (un /32 seulement, après réflexion :"
        echo "  une entrée IPAddressAllow= l'emporte sur IPAddressDeny=) :"
        echo "    sudo systemctl edit neo-tools"
        echo "  puis, dans l'éditeur :"
        echo "    [Service]"
        for ns in $need; do
            echo "    IPAddressAllow=$(allow_entry "$ns")"
        done
        echo "  puis : sudo systemctl restart neo-tools"
        echo "  et le MÊME bloc pour le démon MCP (mêmes règles réseau) :"
        echo "    sudo systemctl edit neo-mcp   puis : sudo systemctl restart neo-mcp.socket"
        case " $need " in
            *" 100."* | *" fd7a:"*) echo "  ATTENTION : un résolveur du tailnet autre que 100.100.100.100 est un autre nœud (ou l'adresse Tailscale du VPS) : ne l'ouvrir qu'en connaissance de cause." ;;
        esac
        case " $need " in
            *" 169.254."*) echo "  ATTENTION : 169.254.0.0/16 contient le service de métadonnées du cloud (169.254.169.254) : l'ouvrir donne aux outils les identifiants de l'instance. Préférer un résolveur public ou le stub systemd-resolved." ;;
        esac
        echo "  (ou : sudo ./install.sh install --allow-resolvers, qui écrit ce drop-in pour MagicDNS et les résolveurs privés, pour les deux unités ; tailnet autre, lien local : confirmation interactive)"
        echo
    fi
}

[ -z "${NEO_DIAGNOSE_LIB:-}" ] || return 0

section "Système"
arch=$(uname -m)
case $arch in x86_64 | aarch64) ok "architecture $arch (cible de compilation : $arch-unknown-linux-gnu)" ;; *) warn "architecture $arch : les archives sont x86_64 et aarch64, compiler pour $arch" ;; esac
if [ -r /etc/os-release ]; then
    # shellcheck disable=SC1091
    . /etc/os-release
    ok "distribution : ${PRETTY_NAME:-inconnue}"
fi
rel=$(uname -r)
if kernel_at_least 5 6; then ok "noyau $rel >= 5.6 (openat2 : confinement des outils fichiers)"; else miss "noyau $rel < 5.6 : pas d'openat2, le démon refuse de démarrer"; fi
if kernel_at_least 5 9; then ok "noyau >= 5.9 (close_range : aucun descripteur hérité par le shell)"; else miss "noyau < 5.9 : pas de close_range, shell_exec échoue"; fi
if kernel_at_least 5 14; then ok "noyau >= 5.14 (cgroup.kill : arrêt d'un appel en entier)"; else miss "noyau < 5.14 : pas de cgroup.kill, shell_exec est refusé"; fi
mem_kb=$(awk '/^MemTotal:/ {print $2}' /proc/meminfo)
swap_kb=$(awk '/^SwapTotal:/ {print $2}' /proc/meminfo)
avail_kb=$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo)
ok "mémoire : $((mem_kb / 1024)) Mio, disponible : $((${avail_kb:-0} / 1024)) Mio, swap : $((swap_kb / 1024)) Mio (serveur <= 350M, outils <= 400M, MCP <= 288M)"
if [ "$mem_kb" -lt 900000 ]; then warn "moins de 900 Mio de RAM : les plafonds 350M + 400M laissent peu au système"; fi
# La somme des plafonds des trois unités, 350 + 400 + 288 = 1038 Mo
# (MemoryMax= en Mio : 1038 Mio = 1062912 Kio), dépasse 1 Go : accepté, les
# MemoryHigh= freinent avant ; ici, on dit seulement de combien.
caps_kb=$(((350 + 400 + 288) * 1024))
if [ "$mem_kb" -lt "$caps_kb" ]; then
    warn "RAM totale $((mem_kb / 1024)) Mio < somme des plafonds 350 + 400 + 288 = 1038 Mio (serveur, outils, MCP) : accepté, un OOM du noyau reste possible si les trois atteignent leur plafond ; parade : mcp.max_live: 1 et préférer les serveurs MCP HTTP"
else
    ok "RAM totale >= somme des plafonds 350 + 400 + 288 = 1038 Mio"
fi
if [ -n "${avail_kb:-}" ] && [ "$avail_kb" -lt "$caps_kb" ]; then
    warn "mémoire disponible maintenant $((avail_kb / 1024)) Mio < 1038 Mio : les trois unités ne peuvent pas atteindre leurs plafonds ensemble (MemoryHigh freine, puis OOM)"
fi

section "systemd et cgroups"
if command -v systemctl >/dev/null 2>&1; then
    sdver=$(systemctl --version | awk 'NR==1 {print $2}')
    sdver=${sdver%%[!0-9]*}
    if [ "${sdver:-0}" -ge 247 ]; then
        ok "systemd $sdver >= 247 (ProtectProc=invisible, ProcSubset=pid)"
    else
        miss "systemd ${sdver:-?} < 247 : ProtectProc/ProcSubset ignorés, /proc du serveur visible des outils"
    fi
else
    miss "systemctl absent : les unités ne peuvent pas être installées"
fi
fstype=$(stat -f -c %T /sys/fs/cgroup 2>/dev/null || echo absent)
if [ "$fstype" = cgroup2fs ]; then ok "cgroup v2 monté sur /sys/fs/cgroup"; else miss "cgroup v2 absent (/sys/fs/cgroup : $fstype) : shell_exec est refusé"; fi
if [ -r /sys/fs/cgroup/cgroup.controllers ]; then
    ctrls=$(cat /sys/fs/cgroup/cgroup.controllers)
    for c in memory pids cpu; do
        case " $ctrls " in *" $c "*) ok "contrôleur $c disponible" ;; *) miss "contrôleur $c absent de la racine des cgroups" ;; esac
    done
fi
if [ -e /sys/fs/cgroup/cgroup.kill ] || [ -n "$(find /sys/fs/cgroup -maxdepth 2 -name cgroup.kill -print -quit 2>/dev/null)" ]; then
    ok "cgroup.kill présent"
else
    miss "cgroup.kill absent (Linux >= 5.14 requis)"
fi
if [ -d /sys/fs/bpf ] || grep -qs '^CONFIG_CGROUP_BPF=y' "/boot/config-$rel"; then
    ok "BPF de cgroup (IPAddressDeny=) a priori disponible"
else
    warn "support BPF de cgroup non confirmé : IPAddressDeny= pourrait être ignoré (verify-isolation.sh, critère 2, le dira)"
fi
if [ "$(id -u)" -eq 0 ] && command -v systemd-run >/dev/null 2>&1 && [ "$fstype" = cgroup2fs ]; then
    # Délégation à un utilisateur non root, comme neo-tools.service (le
    # script entre apostrophes s'exécute dans le service transitoire).
    # shellcheck disable=SC2016
    out=$(systemd-run --quiet --wait --pipe --collect -p Delegate=yes -p User=nobody \
        /bin/sh -c 'cg=/sys/fs/cgroup$(sed -n "s/^0:://p" /proc/self/cgroup); if [ -w "$cg/cgroup.subtree_control" ] && [ -w "$cg/cgroup.procs" ]; then echo DELEGUE; else echo NON; fi; echo "CTRL $(cat "$cg/cgroup.controllers")"' 2>&1 || true)
    case $out in
        *DELEGUE*) ok "délégation non root (Delegate=yes, User=nobody) : sous-arbre inscriptible ; ${out##*CTRL }" ;;
        *) miss "délégation non root inopérante ($out)" ;;
    esac
else
    warn "délégation non testée (root, systemd-run et cgroup v2 requis)"
fi

section "Utilisateurs"
for u in neo neo-tools neo-mcp; do
    if id "$u" >/dev/null 2>&1; then ok "utilisateur $u : $(id "$u")"; else warn "utilisateur $u absent (créé par systemd-sysusers, voir docs/installation/vps-linux.md)"; fi
done
# Aucun utilisateur dans le groupe d'un autre (shell_exec ne lit
# pas les secrets d'un serveur MCP, un serveur MCP ne lit pas ceux du serveur).
for a in neo neo-tools neo-mcp; do
    for b in neo neo-tools neo-mcp; do
        [ "$a" = "$b" ] && continue
        if id "$a" >/dev/null 2>&1 && id "$b" >/dev/null 2>&1; then
            if id -nG "$a" | tr ' ' '\n' | grep -qxF "$(id -gn "$b")"; then
                miss "$a est membre du groupe de $b : à retirer"
            fi
        fi
    done
done
if id neo-tools >/dev/null 2>&1 && id neo >/dev/null 2>&1 && ! id -nG neo-tools | tr ' ' '\n' | grep -qxF "$(id -gn neo)"; then
    ok "neo-tools n'est pas dans le groupe du serveur"
fi
for d in /var/lib/neo /var/lib/private/neo; do
    if [ -d "$d" ]; then
        info=$(stat -c '%U %a' "$d" 2>/dev/null || echo '? ?')
        case $info in *" 700") ok "$d : $info" ;; *) warn "$d : $info (attendu 0700)" ;; esac
    fi
done

section "Disque des outils"
if command -v mountpoint >/dev/null 2>&1 && mountpoint -q /var/lib/neo-tools 2>/dev/null; then
    ok "/var/lib/neo-tools est un système de fichiers dédié : $(df -hP /var/lib/neo-tools | awk 'NR==2 {print $2" au total, "$4" libres"}')"
else
    warn "/var/lib/neo-tools n'est pas encore un système de fichiers dédié (neo-tools.service refusera de démarrer)"
fi
if [ -e /dev/loop-control ] || command -v losetup >/dev/null 2>&1; then ok "périphériques loop disponibles (image de taille fixe)"; else miss "pas de périphérique loop : voir docs/administration/isolated-tools.md § 2 pour une alternative (partition dédiée)"; fi
ok "racine : $(df -hP / | awk 'NR==2 {print $4" libres sur "$2}')"

section "Réseau"
if command -v ss >/dev/null 2>&1; then
    while read -r addr proc; do
        case $addr in
            127.* | "[::1]"*) ok "écoute locale $addr $proc" ;;
            *) warn "écoute exposée $addr $proc" ;;
        esac
    done < <(ss -Hltnp 2>/dev/null | awk '{print $4, $6}')
    if ss -Hltn 2>/dev/null | awk '{print $4}' | grep -q ':9119$'; then
        if ss -Hltn | awk '{print $4}' | grep ':9119$' | grep -qv '^127\.'; then miss "le port 9119 écoute hors loopback"; else ok "port 9119 sur la loopback seulement"; fi
    else
        warn "rien n'écoute sur 9119 (serveur arrêté ?)"
    fi
else
    warn "ss absent (iproute2) : ports non listés"
fi
if command -v tailscale >/dev/null 2>&1; then
    ok "tailscale $(tailscale version 2>/dev/null | head -n1), adresse $(tailscale ip -4 2>/dev/null | head -n1 || echo '?')"
    if tailscale funnel status 2>/dev/null | grep -q 'Funnel on'; then miss "Tailscale Funnel est actif : à couper"; fi
else
    warn "tailscale absent"
fi

section "DNS des outils"
# neo-tools.service refuse la loopback, le tailnet et les plages privées et
# de lien local, sauf les adresses de IPAddressAllow= : 127.0.0.53 et
# 127.0.0.54 par défaut (stubs de systemd-resolved), le reste en drop-in.
dns_section

section "Isolement des commandes (mode Code, panneau Git)"
# neo lance son git local sans réseau : l'unité et le noyau doivent permettre un espace de noms utilisateur et réseau.
isolation_section

section "Démon MCP"
# Les serveurs MCP stdio tournent sous neo-mcp.service ; leur commande est
# un chemin absolu (npx, uvx, ... refusés sauf --mcp-allow-launchers).
if command -v systemctl >/dev/null 2>&1; then
    for u in neo-mcp.socket neo-mcp.service; do
        if systemctl cat "$u" >/dev/null 2>&1; then
            ok "$u installé ($(systemctl is-active "$u" 2>/dev/null || true))"
        else
            warn "$u non installé (deploy/install.sh l'installe ; docs/administration/mcp-servers.md)"
        fi
    done
    if systemctl cat neo-mcp.service >/dev/null 2>&1 && systemctl cat neo-tools.service >/dev/null 2>&1; then
        # Triées : systemd les rend dans un ordre quelconque, différent d'une unité à l'autre.
        mdeny=$(systemctl show -p IPAddressDeny --value neo-mcp.service 2>/dev/null | tr ' ' '\n' | sort | tr '\n' ' ')
        tdeny=$(systemctl show -p IPAddressDeny --value neo-tools.service 2>/dev/null | tr ' ' '\n' | sort | tr '\n' ' ')
        mallow=$(systemctl show -p IPAddressAllow --value neo-mcp.service 2>/dev/null | tr ' ' '\n' | sort | tr '\n' ' ')
        tallow=$(systemctl show -p IPAddressAllow --value neo-tools.service 2>/dev/null | tr ' ' '\n' | sort | tr '\n' ' ')
        if [ "$mdeny" = "$tdeny" ]; then ok "IPAddressDeny= identique pour neo-mcp et neo-tools"; else miss "IPAddressDeny= de neo-mcp ($mdeny) différent de celui de neo-tools ($tdeny) : unité à jour ?"; fi
        if [ "$mallow" = "$tallow" ]; then
            ok "IPAddressAllow= (résolveurs) identique pour neo-mcp et neo-tools : $mallow"
        else
            warn "IPAddressAllow= différent : neo-mcp « $mallow », neo-tools « $tallow » : les serveurs MCP n'auront pas le même DNS (sudo ./install.sh install --allow-resolvers reporte le drop-in)"
        fi
        if systemctl show -p ExecStart --value neo-mcp.service 2>/dev/null | grep -q -- '--allow-launchers'; then
            warn "lanceurs MCP permis (--allow-launchers) : npx, uvx, ... téléchargent du code à chaque démarrage (risque accepté)"
        fi
    fi
fi
if [ -S /run/neo/mcp.sock ]; then
    sinfo=$(stat -c '%A %U %G' /run/neo/mcp.sock 2>/dev/null || echo '?')
    if [ "$sinfo" = "srw------- neo neo" ]; then ok "/run/neo/mcp.sock : $sinfo"; else miss "/run/neo/mcp.sock : $sinfo (attendu srw------- neo neo : le démon MCP ne vérifie pas son pair)"; fi
fi
if [ -d /var/lib/neo-mcp ]; then
    info=$(stat -c '%U %a' /var/lib/neo-mcp 2>/dev/null || echo '? ?')
    case $info in "neo-mcp 700") ok "/var/lib/neo-mcp : $info" ;; *) miss "/var/lib/neo-mcp : $info (attendu neo-mcp 700)" ;; esac
fi
if command -v node >/dev/null 2>&1; then
    ok "node $(node --version 2>/dev/null || echo '?') : $(command -v node) (serveurs MCP Node : pointer le binaire installé par npm i -g, chemin absolu)"
else
    warn "node absent : pas de serveur MCP Node en stdio (apt install nodejs, ou préférer un serveur MCP HTTP)"
fi
if command -v python3 >/dev/null 2>&1; then
    ok "python3 : $(command -v python3) (serveurs MCP Python ; scripts/contract/fake_mcp.py des critères 16 à 21)"
else
    warn "python3 absent : verify-isolation.sh ne peut pas jouer les critères 16 à 21 (faux serveur MCP en Python)"
fi
for c in npx uvx pipx bunx pnpm pnpx; do
    if command -v "$c" >/dev/null 2>&1; then
        warn "$c présent : refusé comme commande MCP ; installer le paquet une fois puis pointer son binaire (chemin absolu)"
    fi
done

section "Outils du shell"
for c in bash timeout runuser pgrep findmnt; do
    if command -v "$c" >/dev/null 2>&1; then ok "$c"; else warn "$c absent (utilisé par verify-isolation.sh)"; fi
done
if command -v python3 >/dev/null 2>&1; then
    ok "python3 $(python3 -c 'import sys; print("%d.%d.%d" % sys.version_info[:3])' 2>/dev/null || echo '?') (execute_code : le démon le cherche dans son PATH)"
else
    warn "python3 absent : l'outil execute_code sera indisponible (apt install python3)"
fi
if command -v perl >/dev/null 2>&1; then ok "perl (écouteurs de verify-isolation.sh)"; else warn "perl absent (utilisé par verify-isolation.sh : apt install perl-base)"; fi
if command -v getent >/dev/null 2>&1 && [ -z "${NEO_VERIFY_OFFLINE:-}" ]; then
    if getent hosts "${VERIFY_NAME:-example.com}" >/dev/null 2>&1; then
        ok "résolution de ${VERIFY_NAME:-example.com} depuis cette session (root : ne dit rien du pare-feu des outils, c'est le critère 2 de verify-isolation.sh)"
    else
        warn "${VERIFY_NAME:-example.com} ne se résout pas depuis cette session : pas d'Internet ou DNS cassé (web_fetch et web_search en dépendent ; NEO_VERIFY_OFFLINE=1 pour ne pas tester)"
    fi
fi

echo
if [ "$missing" -eq 0 ]; then
    echo "Aucun manque bloquant."
else
    echo "Au moins un manque bloquant (lignes [manque])."
fi
exit "$missing"
