#!/usr/bin/env bash
# Banc de test LOCAL de scripts/verify-isolation.sh, dans un conteneur Linux
# privilégié (jamais un réglage de déploiement). Il reproduit à la main ce que
# font les unités systemd, puis lance le vrai script :
# - utilisateurs neo et neo-tools ;
# - vrai neo-server sous neo (dossier d'état 0700, faux .env témoin) ;
# - vrai neo-toolrunner sous neo-tools, dans un cgroup qui lui est
#   délégué comme le fait Delegate=yes (répertoire et cgroup.procs,
#   cgroup.subtree_control, cgroup.threads donnés à l'utilisateur) ;
# - socket donné ensuite à neo en 0600 (SocketUser/SocketMode) ;
# - /var/lib/neo-tools sur une image ext4 de taille fixe montée en loop,
#   /tmp, /var/tmp et /dev/shm en tmpfs limités (TemporaryFileSystem=) ;
# - IPAddressDeny= émulé par une règle iptables par uid (si disponible) ;
# - IPAddressDeny= étendu émulé de même : 10/8, 172.16/12, 192.168/16,
#   169.254/16 et 100.64/10 refusés à neo-tools (REJECT par uid), et une
#   adresse « publique » factice (11.22.33.44) ajoutée à eth0 pour que les
#   contrôles positifs du web (origine contrôlée du critère 11, écouteur des
#   critères 2 et 14) aient une adresse publique, le conteneur n'en ayant
#   qu'une privée (172.17.x, refusée à l'outil comme sur le VPS) ;
# - stub DNS de systemd-resolved émulé : dnsmasq sur 127.0.0.53 devient le
#   nameserver de /etc/resolv.conf, et IPAddressAllow=127.0.0.53/32
#   127.0.0.54/32 est émulé par des règles ACCEPT placées avant le REJECT ;
# - Utilisateur neo-mcp, vrai démon MCP (neo-toolrunner --mcp) sous
#   neo-mcp dans un cgroup délégué (MemoryMax 288M, TasksMax 160 écrits par
#   root comme le ferait systemd), /var/lib/neo-mcp 0700, socket
#   /run/neo/mcp.sock rendu à neo en 0600, et les MÊMES règles
#   iptables par uid que pour neo-tools (IPAddressDeny= repris des outils).
#
# Ce qu'il ne reproduit PAS : ProtectProc=invisible (critère 18 : seuls les environ
# illisibles y sont prouvés), ProtectSystem=strict,
# InaccessiblePaths, le pare-feu BPF de systemd, l'activation par socket
# (couverte par crates/tools/tests/socket_activation.rs). D'où SYSTEMD=0.
# L'acceptation reste le script lancé sur le VPS. Les critères 10 à 15
# tournent ici avec le vrai démon (filtre SSRF, execute_code, budget CPU) ;
# l'EPERM du pare-feu BPF de systemd y est émulé par un REJECT iptables.
#
# Usage :
#   scripts/linux-verify-isolation.sh              # installation correcte
#   BROKEN=1 scripts/linux-verify-isolation.sh     # installation cassée exprès
#                                                  # (doit échouer)
#   DNS_ALLOW=0 scripts/linux-verify-isolation.sh 2  # stubs DNS NON admis
#                                                  # (critère 2 doit échouer)
#   BLOCK_OUT=1 scripts/linux-verify-isolation.sh 2  # TOUT le TCP sortant de
#                                                  # neo-tools refusé, DNS
#                                                  # compris hors stub : chaque
#                                                  # connexion de l outil échoue,
#                                                  # le contrôle positif TCP du
#                                                  # critère 2 doit échouer
#   TEST_ROOTS=1 scripts/linux-verify-isolation.sh 23 24 25   # racines de l'hôte de test (sinon aucune : critère 22)
#   NEO_VERIFY_OFFLINE=1 ...                    # transmis au script
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMAGE=${IMAGE:-rust:1.94.1}
PLATFORM=${PLATFORM:-}
BROKEN=${BROKEN:-0}
DNS_ALLOW=${DNS_ALLOW:-1}
BLOCK_OUT=${BLOCK_OUT:-0}
NEO_VERIFY_OFFLINE=${NEO_VERIFY_OFFLINE:-0}
TEST_ROOTS=${TEST_ROOTS:-0}

if ! docker info >/dev/null 2>&1; then
    echo "linux-verify-isolation.sh: the docker daemon is not reachable" >&2
    exit 2
fi
plat_args=()
suffix=native
if [ -n "$PLATFORM" ]; then
    plat_args=(--platform "$PLATFORM")
    suffix=${PLATFORM//\//-}
fi

exec docker run --rm ${plat_args[@]+"${plat_args[@]}"} \
    -v "$ROOT":/src:ro \
    -v "neo-cargo-registry-$suffix":/usr/local/cargo/registry \
    -v "neo-target-$suffix":/target \
    -e CARGO_TARGET_DIR=/target -e CARGO_TERM_COLOR=never -e BROKEN="$BROKEN" \
    -e TEST_ROOTS="$TEST_ROOTS" -e DNS_ALLOW="$DNS_ALLOW" -e BLOCK_OUT="$BLOCK_OUT" -e NEO_VERIFY_OFFLINE="$NEO_VERIFY_OFFLINE" \
    -w /src --privileged --cgroupns=private \
    "$IMAGE" bash -c '
set -euo pipefail
cargo build --locked -q -p neo-server -p neo-tools --bins
install -m 0755 /target/debug/neo-server /target/debug/neo-toolrunner /target/debug/neo-toolprobe /usr/local/bin/

# Outils du banc (dans le conteneur seulement).
if ! command -v python3 >/dev/null 2>&1 || ! command -v iptables >/dev/null 2>&1 || ! command -v pgrep >/dev/null 2>&1 || ! command -v mkfs.ext4 >/dev/null 2>&1 || ! command -v dnsmasq >/dev/null 2>&1 || ! command -v ip >/dev/null 2>&1; then
    apt-get update -qq >/dev/null 2>&1 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq iptables procps e2fsprogs dnsmasq-base iproute2 python3 >/dev/null 2>&1 || true
fi

useradd --system --home-dir /var/lib/neo --shell /usr/sbin/nologin neo
useradd --system --home-dir /var/lib/neo-tools --shell /usr/sbin/nologin neo-tools
useradd --system --home-dir /var/lib/neo-mcp --shell /usr/sbin/nologin neo-mcp

# cgroups : le conteneur passe dans "harness", la racine délègue ses
# contrôleurs, neo-tools.service est donné à neo-tools (Delegate=yes).
cg=/sys/fs/cgroup
mkdir -p $cg/harness
for p in $(cat $cg/cgroup.procs); do echo "$p" 2>/dev/null > $cg/harness/cgroup.procs || true; done
echo "+memory +pids +cpu" > $cg/cgroup.subtree_control
svc=$cg/neo-tools.service
mkdir $svc
chown neo-tools: $svc $svc/cgroup.procs $svc/cgroup.subtree_control $svc/cgroup.threads
# neo-mcp.service, délégué à neo-mcp ; ses plafonds d unité restent
# à root (comme MemoryMax=288M et TasksMax=160 posés par systemd).
msvc=$cg/neo-mcp.service
mkdir $msvc
echo 301989888 > $msvc/memory.max
echo 160 > $msvc/pids.max
echo 0 > $msvc/memory.swap.max 2>/dev/null || true
chown neo-mcp: $msvc $msvc/cgroup.procs $msvc/cgroup.subtree_control $msvc/cgroup.threads
install -d -m 0700 -o neo-mcp -g neo-mcp /var/lib/neo-mcp

# État du serveur : 0700, avec un faux .env témoin (aucune vraie clé ici).
install -d -m 0700 -o neo -g neo /var/lib/neo
( umask 077; echo "FAKE_LLM_KEY=not-a-real-key" > /var/lib/neo/.env )
chown neo: /var/lib/neo/.env

# Disque des outils : image ext4 de taille fixe (repli tmpfs si pas de loop).
mkdir -p /var/lib/neo-tools
truncate -s 256M /root/neo-tools.img
if mkfs.ext4 -q -F /root/neo-tools.img && mount -o loop /root/neo-tools.img /var/lib/neo-tools; then
    echo "banc : /var/lib/neo-tools = image ext4 256 Mio en loop"
else
    mount -t tmpfs -o size=256M tmpfs /var/lib/neo-tools
    echo "banc : loop indisponible, /var/lib/neo-tools = tmpfs 256 Mio"
fi
chown neo-tools: /var/lib/neo-tools && chmod 0700 /var/lib/neo-tools
mount -t tmpfs -o size=64M,mode=1777 tmpfs /tmp
mount -t tmpfs -o size=64M,mode=1777 tmpfs /var/tmp
mount -o remount,size=16M /dev/shm

# Pare-feu par uid (émule IPAddressDeny=127.0.0.0/8 de neo-tools.service).
# Stub DNS sur 127.0.0.53 (comme systemd-resolved), relayant vers le
# résolveur d origine du conteneur.
upstream=$(awk '\''$1 == "nameserver" {print $2; exit}'\'' /etc/resolv.conf)
if command -v dnsmasq >/dev/null 2>&1 && [ -n "$upstream" ] &&
    dnsmasq --listen-address=127.0.0.53 --bind-interfaces --port=53 --no-resolv --server="$upstream" --user=root --pid-file=/run/dnsmasq-bench.pid 2>/dev/null; then
    echo "nameserver 127.0.0.53" > /etc/resolv.conf
    echo "banc : stub DNS 127.0.0.53 (dnsmasq vers $upstream) dans /etc/resolv.conf"
else
    echo "banc : PAS de stub DNS sur la loopback (résolveur $upstream inchangé)"
fi
if [ "$BROKEN" != 1 ] && [ "$DNS_ALLOW" = 1 ] && command -v iptables >/dev/null 2>&1; then
    iptables -A OUTPUT -m owner --uid-owner neo-tools -d 127.0.0.53/32 -j ACCEPT
    iptables -A OUTPUT -m owner --uid-owner neo-tools -d 127.0.0.54/32 -j ACCEPT
    iptables -A OUTPUT -m owner --uid-owner neo-mcp -d 127.0.0.53/32 -j ACCEPT
    iptables -A OUTPUT -m owner --uid-owner neo-mcp -d 127.0.0.54/32 -j ACCEPT
    echo "banc : 127.0.0.53 et 127.0.0.54 admis à neo-tools (IPAddressAllow émulé)"
else
    echo "banc : stubs DNS NON admis à neo-tools"
fi
if [ "$BROKEN" != 1 ] && command -v iptables >/dev/null 2>&1 &&
    iptables -A OUTPUT -m owner --uid-owner neo-tools -d 127.0.0.0/8 -j REJECT 2>/dev/null &&
    iptables -A OUTPUT -m owner --uid-owner neo-mcp -d 127.0.0.0/8 -j REJECT 2>/dev/null; then
    echo "banc : loopback refusé à neo-tools et neo-mcp (iptables owner)"
else
    echo "banc : PAS de pare-feu par uid (critère 2 attendu en échec)"
fi
# Le reste des plages de IPAddressDeny= (privé, lien local, CGNAT), par
# uid, comme pour la loopback ; l adresse factice publique est ajoutée avant.
if command -v ip >/dev/null 2>&1; then
    dev=$(ip route show default 2>/dev/null | awk '\''{print $5; exit}'\'')
    if [ -n "$dev" ] && ip addr add 11.22.33.44/32 dev "$dev" 2>/dev/null; then
        echo "banc : adresse publique factice 11.22.33.44 ajoutée à $dev (hostname -I : $(hostname -I))"
    else
        echo "banc : pas d adresse publique factice (ip addr add a échoué) : critères 11 et 14 en repli ou SAUT"
    fi
else
    echo "banc : iproute2 absent, pas d adresse publique factice : critères 11 et 14 en repli ou SAUT"
fi
if [ "$BROKEN" != 1 ] && command -v iptables >/dev/null 2>&1; then
    for r in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10; do
        iptables -A OUTPUT -m owner --uid-owner neo-tools -d $r -j REJECT 2>/dev/null || echo "banc : REJECT $r impossible"
        iptables -A OUTPUT -m owner --uid-owner neo-mcp -d $r -j REJECT 2>/dev/null || echo "banc : REJECT $r (neo-mcp) impossible"
    done
    echo "banc : 10/8, 172.16/12, 192.168/16, 169.254/16, 100.64/10 refusés à neo-tools (IPAddressDeny émulé)"
fi
if [ "$BLOCK_OUT" = 1 ] && command -v iptables >/dev/null 2>&1; then
    iptables -A OUTPUT -m owner --uid-owner neo-tools -p tcp -j REJECT --reject-with tcp-reset
    echo "banc : TOUT le TCP sortant refusé à neo-tools (BLOCK_OUT=1, critère 2 attendu en échec)"
fi

if [ "$BROKEN" = 1 ]; then
    echo "banc : installation CASSÉE exprès (dossier d état 0755, .env 0644)"
    chmod 0755 /var/lib/neo
    chmod 0644 /var/lib/neo/.env
fi

# Par défaut AUCUNE racine (critère 22 ; 23 à 25 sautés). TEST_ROOTS=1 : deux racines de test, une
# ro (montage lié en lecture seule, comme ReadOnlyPaths=) et une rw (critères 23 à 25 ; 22 sauté).
if [ "$TEST_ROOTS" = 1 ]; then
    install -d -m 0755 /srv/test/ro /srv/test/rw
    chown neo-tools: /srv/test/rw
    mount --bind /srv/test/ro /srv/test/ro && mount -o remount,bind,ro /srv/test/ro
    install -d -m 0755 -o root -g root /etc/neo
    printf "testro:ro:/srv/test/ro\ntestrw:rw:/srv/test/rw\n" >/etc/neo/tools-roots
    chmod 0644 /etc/neo/tools-roots
    echo "banc : racines testro (ro monté) et testrw (rw)"
fi

# Le serveur (vrai binaire) sous neo, avec une variable témoin.
setpriv --reuid=neo --regid=neo --init-groups \
    env -i PATH=/usr/bin:/bin NEO_HOME=/var/lib/neo FAKE_LLM_KEY=not-a-real-key \
    /usr/local/bin/neo-server >/var/log-server.txt 2>&1 &
server_pid=$!
for _ in $(seq 100); do
    (exec 3<>/dev/tcp/127.0.0.1/9119) 2>/dev/null && break
    sleep 0.1
done

# Le démon sous neo-tools dans son cgroup délégué. Le socket : lié par le
# démon dans un dossier provisoirement à lui, puis rendu à neo en 0600 et
# le dossier à root (ce que fait neo-tools.socket).
install -d -m 0755 -o neo-tools /run/neo
( cd /var/lib/neo-tools && sh -c "echo \$\$ > $svc/cgroup.procs; exec setpriv --reuid=neo-tools --regid=neo-tools --init-groups env -i PATH=/usr/bin:/bin /usr/local/bin/neo-toolrunner --socket /run/neo/tools.sock --workspaces /var/lib/neo-tools/workspaces --roots-file /etc/neo/tools-roots" >/var/log-daemon.txt 2>&1 & )
for _ in $(seq 100); do [ -S /run/neo/tools.sock ] && break; sleep 0.1; done
# Le démon MCP, de même, sous neo-mcp dans son cgroup délégué.
chown neo-mcp: /run/neo
( cd /var/lib/neo-mcp && sh -c "echo \$\$ > $msvc/cgroup.procs; exec setpriv --reuid=neo-mcp --regid=neo-mcp --init-groups env -i PATH=/usr/bin:/bin /usr/local/bin/neo-toolrunner --mcp --socket /run/neo/mcp.sock --mcp-state /var/lib/neo-mcp --max-live 2" >/var/log-mcp.txt 2>&1 & )
for _ in $(seq 100); do [ -S /run/neo/mcp.sock ] && break; sleep 0.1; done
chown root: /run/neo
chown neo: /run/neo/tools.sock && chmod 0600 /run/neo/tools.sock
chown neo: /run/neo/mcp.sock && chmod 0600 /run/neo/mcp.sock
sed "s/^/démon : /" /var/log-daemon.txt
sed "s/^/démon MCP : /" /var/log-mcp.txt

echo "=== verify-isolation.sh (SYSTEMD=0)"
rc=0
NEO_VERIFY_OFFLINE=$NEO_VERIFY_OFFLINE SYSTEMD=0 SERVER_PID=$server_pid SERVER_PORT=9119 /src/scripts/verify-isolation.sh "$@" || rc=$?
echo "=== code de sortie : $rc"
exit $rc
' bash "$@"
