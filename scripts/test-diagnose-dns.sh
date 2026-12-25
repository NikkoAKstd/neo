#!/usr/bin/env bash
# Auto-test (sans VPS) de la détection des résolveurs DNS et de l'unité réseau
# des outils :
#  - l'unité deploy/neo-tools.service refuse toutes les plages exigées et
#    garde IPAddressAllow= limité aux stubs de systemd-resolved ;
#  - denied_range de scripts/diagnose-vps.sh et celle de deploy/install.sh
#    répondent pareil, sur un tableau d'adresses, et chaque plage qu'elles
#    nomment figure dans IPAddressDeny= ;
#  - la section « DNS des outils » du diagnostic, sur de faux resolv.conf et
#    une fausse sortie de resolvectl, signale les résolveurs en plage refusée
#    et imprime le bloc `systemctl edit` exact ;
#  - step_resolvers d'install.sh (dry-run, faux resolv.conf) ;
#  - L'unité deploy/neo-mcp.service a le même réseau que celle des
#    outils, et step_mcp_resolvers reporte (miroir) le drop-in de résolveurs.
# Non couvert ici : le pare-feu BPF de systemd lui-même (VPS : verify-isolation.sh).
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
UNIT=$ROOT/deploy/neo-tools.service
DIAG=$ROOT/scripts/diagnose-vps.sh
INSTALL=$ROOT/deploy/install.sh
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
fails=0
pass() { printf 'ok    %s\n' "$1"; }
fail() {
    printf 'ÉCHEC %s\n' "$1"
    fails=$((fails + 1))
}
contains() { if grep -Fq -- "$3" <<<"$2"; then pass "$1"; else fail "$1 (manque : $3)"; fi; }
lacks_re() { if grep -Eq -- "$3" <<<"$2"; then fail "$1 (présent : $3)"; else pass "$1"; fi; }
lacks() { if grep -Fq -- "$3" <<<"$2"; then fail "$1 (présent : $3)"; else pass "$1"; fi; }

bash -n "$DIAG" && bash -n "$INSTALL" || {
    echo "ÉCHEC bash -n"
    exit 1
}

# ------------------------------------------------------------------ l'unité
deny=$(sed -n 's/^IPAddressDeny=//p' "$UNIT")
allow=$(sed -n 's/^IPAddressAllow=//p' "$UNIT")
for r in 127.0.0.0/8 ::1/128 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10 fc00::/7 fe80::/10 fd7a:115c:a1e0::/48; do
    case " $deny " in *" $r "*) pass "unité : IPAddressDeny contient $r" ;; *) fail "unité : IPAddressDeny sans $r" ;; esac
done
[ "$(printf '%s\n' "$deny" | grep -c .)" = 1 ] && pass "unité : une seule ligne IPAddressDeny" || fail "unité : plusieurs lignes IPAddressDeny"
[ "$allow" = "127.0.0.53/32 127.0.0.54/32" ] && pass "unité : IPAddressAllow limité aux stubs de systemd-resolved" || fail "unité : IPAddressAllow inattendu ($allow)"
grep -q '^IPAddressAllow=any' "$UNIT" && fail "unité : IPAddressAllow=any" || pass "unité : pas d'IPAddressAllow=any"
grep -qE '^#[[:space:]]*IPAddressAllow=100\.100\.100\.100/32' "$UNIT" && pass "unité : drop-in MagicDNS documenté en commentaire" || fail "unité : exemple de drop-in absent"

# L'unité MCP reprend EXACTEMENT le réseau des outils.
MCPU=$ROOT/deploy/neo-mcp.service
mdeny=$(sed -n 's/^IPAddressDeny=//p' "$MCPU")
mallow=$(sed -n 's/^IPAddressAllow=//p' "$MCPU")
[ -n "$mdeny" ] && [ "$mdeny" = "$deny" ] && pass "unité MCP : IPAddressDeny identique à celui des outils" || fail "unité MCP : IPAddressDeny différent ($mdeny)"
[ "$mallow" = "$allow" ] && pass "unité MCP : IPAddressAllow identique (stubs de systemd-resolved)" || fail "unité MCP : IPAddressAllow différent ($mallow)"
grep -q '^IPAddressAllow=any' "$MCPU" && fail "unité MCP : IPAddressAllow=any" || pass "unité MCP : pas d'IPAddressAllow=any"
[ "$(sed -n 's/^RestrictAddressFamilies=//p' "$MCPU")" = "$(sed -n 's/^RestrictAddressFamilies=//p' "$UNIT")" ] && pass "unité MCP : mêmes familles d'adresses" || fail "unité MCP : RestrictAddressFamilies différent"

# -------------------------------------------------- denied_range : diagnose
LIBI=$WORK/install-lib.sh
sed '$d' "$INSTALL" >"$LIBI"
table=(
    "10.1.2.3|10.0.0.0/8" "172.15.0.1|" "172.16.0.1|172.16.0.0/12" "172.31.255.1|172.16.0.0/12" "172.32.0.1|"
    "192.168.1.1|192.168.0.0/16" "169.254.169.254|169.254.0.0/16" "100.100.100.100|100.64.0.0/10" "100.63.0.1|"
    "100.127.255.254|100.64.0.0/10" "100.128.0.1|" "8.8.8.8|" "1.1.1.1|" "127.0.0.1|127.0.0.0/8 ::1" "::1|127.0.0.0/8 ::1"
    "fd7a:115c:a1e0::53|fd7a:115c:a1e0::/48 (tailnet)" "FD00::1|fc00::/7" "fc00::1|fc00::/7" "fe80::1%eth0|fe80::/10"
    "FEB0::1|fe80::/10" "fec0::1|" "2001:4860:4860::8888|"
)
for row in "${table[@]}"; do
    addr=${row%%|*}
    want=${row#*|}
    got_d=$(NEO_DIAGNOSE_LIB=1 bash -c 'source "$1"; denied_range "$2"' _ "$DIAG" "$addr" </dev/null)
    got_i=$(bash -c 'source "$1"; denied_range "$2"' _ "$LIBI" "$addr" </dev/null)
    [ "$got_d" = "$want" ] && pass "diagnose : $addr -> '${want:-aucune}'" || fail "diagnose : $addr -> '$got_d' (attendu '$want')"
    [ "$got_i" = "$got_d" ] && pass "install : $addr répond comme diagnose" || fail "install : $addr -> '$got_i' != diagnose '$got_d'"
    # Chaque plage nommée figure dans IPAddressDeny=.
    if [ -n "$want" ]; then
        for tok in ${want// (tailnet)/}; do
            case $tok in
                ::1) tok=::1/128 ;;
            esac
            case " $deny " in *" $tok "*) ;; *) fail "plage $tok (pour $addr) absente de IPAddressDeny" ;; esac
        done
    fi
done

# ------------------------------------------------ section DNS du diagnostic
run_dns() { # RESOLV_CONF_CONTENU [RESOLVECTL_SORTIE]
    printf '%b' "$1" >"$WORK/resolv.conf"
    printf '%b' "${2:-}" >"$WORK/resolvectl.out"
    NEO_DIAGNOSE_LIB=1 RESOLV_CONF="$WORK/resolv.conf" RC_OUT="$WORK/resolvectl.out" bash -c '
        source "$1"
        resolvectl_servers() { cat "$RC_OUT"; }
        dns_section' _ "$DIAG" </dev/null 2>&1
}
out=$(run_dns 'nameserver 127.0.0.53\n')
contains "stub resolved : [ok]" "$out" "[ok]        résolveur 127.0.0.53"
lacks "stub resolved : pas de bloc systemctl edit" "$out" "systemctl edit"

out=$(run_dns 'nameserver 10.0.0.2\nnameserver 8.8.8.8\n')
contains "10.0.0.2 : [manque] avec la plage" "$out" "[manque]    résolveur 10.0.0.2 : dans la plage refusée 10.0.0.0/8"
contains "8.8.8.8 : [ok]" "$out" "[ok]        résolveur 8.8.8.8"
contains "bloc : systemctl edit" "$out" "sudo systemctl edit neo-tools"
contains "bloc : IPAddressAllow exact" "$out" "IPAddressAllow=10.0.0.2/32"
lacks "bloc : pas d'entrée pour 8.8.8.8" "$out" "IPAddressAllow=8.8.8.8"

out=$(run_dns 'nameserver 100.100.100.100\n')
contains "MagicDNS : [attention] avec la plage" "$out" "[attention] résolveur 100.100.100.100 (Tailscale MagicDNS) : dans 100.64.0.0/10"
contains "MagicDNS : IPAddressAllow exact" "$out" "IPAddressAllow=100.100.100.100/32"

out=$(run_dns 'nameserver 169.254.169.254\n')
contains "métadonnées : plage signalée" "$out" "169.254.0.0/16"
contains "métadonnées : avertissement identifiants" "$out" "identifiants de l'instance"

out=$(run_dns 'nameserver fd00::53\n')
contains "IPv6 ULA : /128" "$out" "IPAddressAllow=fd00::53/128"

out=$(run_dns 'search example.com\n')
contains "aucun nameserver : [manque]" "$out" "[manque]"

out=$(run_dns 'nameserver 127.0.0.53\n' '10.0.0.2\n192.168.1.1\n')
contains "resolvectl : adresse privée en information" "$out" "[info]      systemd-resolved interroge 10.0.0.2 (dans 10.0.0.0/8)"
lacks "resolvectl : pas de bloc pour un résolveur que resolved joint lui-même" "$out" "systemctl edit"

# resolvectl_servers : analyse d'une vraie forme de sortie.
cat >"$WORK/fake-resolvectl" <<'FAKE'
#!/bin/sh
cat <<'OUT'
Global
       Protocols: +LLMNR
Link 2 (eth0)
    Current Scopes: DNS
Current DNS Server: 10.0.0.2
       DNS Servers: 10.0.0.2 10.0.0.3
                    fd00::2
        DNS Domain: ~.
OUT
FAKE
chmod +x "$WORK/fake-resolvectl"
got=$(NEO_DIAGNOSE_LIB=1 PATH="$WORK:$PATH" bash -c 'source "$1"; ln -sf "$2" "$3/resolvectl"; resolvectl_servers | tr "\n" " "' _ "$DIAG" "$WORK/fake-resolvectl" "$WORK" </dev/null)
[ "$got" = "10.0.0.2 10.0.0.3 fd00::2 " ] && pass "resolvectl_servers : analyse de 'resolvectl status'" || fail "resolvectl_servers : '$got'"

# ------------------------------------------------- install.sh : step_resolvers
inst() { # RESOLV_CONF_CONTENU [options] : plan du dry-run
    printf '%b' "$1" >"$WORK/resolv2.conf"
    shift
    bash -c 'source "$1"; RESOLV_CONF="$2"; DRY=1; YES=1; ALLOW_MAGICDNS=${3:-0}; UNIT_DIR=$4; RESOLVER_DROPIN=$4/d/resolver.conf; MAGICDNS_DROPIN=$4/d/magicdns.conf; MAGICDNS_DROPIN_DIR=$4/d; step_resolvers' _ "$LIBI" "$WORK/resolv2.conf" "${1:-0}" "$WORK/units" </dev/null 2>&1 || true
}
mkdir -p "$WORK/units"
out=$(inst 'nameserver 127.0.0.53\n')
contains "install : stub resolved, rien à ouvrir" "$out" "rien à ouvrir"
out=$(inst 'nameserver 10.0.0.2\n')
contains "install : résolveur privé détecté sans option : DNS non ouvert" "$out" "DNS des outils non ouvert"
out=$(inst 'nameserver 10.0.0.2\n' 1)
contains "install : --allow-resolvers : drop-in prévu" "$out" "IPAddressAllow=10.0.0.2/32"
out=$(inst 'nameserver 100.100.100.100\n' 1)
contains "install : MagicDNS avec l'option : drop-in prévu" "$out" "IPAddressAllow=100.100.100.100/32"
out=$(inst 'nameserver 169.254.169.254\n' 1)
contains "install : 169.254.x jamais par l'option seule" "$out" "DNS des outils non ouvert"
lacks "install : 169.254.x : aucun drop-in prévu" "$out" "écrire"

# Le drop-in de résolveurs des outils est reporté à l'unité MCP (miroir).
minst() { # RESOLV_CONF_CONTENU OPTION : step_resolvers puis step_mcp_resolvers (dry-run)
    printf '%b' "$1" >"$WORK/resolv3.conf"
    bash -c 'source "$1"; RESOLV_CONF="$2"; DRY=1; YES=1; ALLOW_MAGICDNS=$3; UNIT_DIR=$4; RESOLVER_DROPIN=$4/d/resolver.conf; MAGICDNS_DROPIN=$4/d/magicdns.conf; MAGICDNS_DROPIN_DIR=$4/d; MCP_DROPIN_DIR=$4/m; MCP_RESOLVER_DROPIN=$4/m/resolver.conf; step_resolvers; step_mcp_resolvers' _ "$LIBI" "$WORK/resolv3.conf" "$2" "$WORK/munits" </dev/null 2>&1 || true
}
mkdir -p "$WORK/munits/d" "$WORK/munits/m"
out=$(minst 'nameserver 10.0.0.2\n' 1)
contains "MCP : drop-in planifié des outils reporté" "$out" "écrire $WORK/munits/m/resolver.conf (copie de drop-in planifié des outils) : IPAddressAllow=10.0.0.2/32"
out=$(minst 'nameserver 127.0.0.53\n' 0)
contains "MCP : rien à reporter sans drop-in des outils" "$out" "aucun résolveur à reporter"
printf '[Service]\nIPAddressAllow=100.100.100.100/32\n' >"$WORK/munits/d/resolver.conf"
out=$(minst 'nameserver 127.0.0.53\n' 0)
contains "MCP : drop-in existant des outils reporté (mise à niveau)" "$out" "copie de $WORK/munits/d/resolver.conf) : IPAddressAllow=100.100.100.100/32"
printf '[Service]\nIPAddressAllow=100.100.100.100/32\n' >"$WORK/munits/m/resolver.conf"
out=$(minst 'nameserver 127.0.0.53\n' 0)
contains "MCP : déjà identique, rien à faire" "$out" "déjà identique"
printf '[Service]\nIPAddressAllow=127.0.0.1/32\n' >"$WORK/munits/d/resolver.conf"
out=$(minst 'nameserver 127.0.0.53\n' 0)
contains "MCP : drop-in des outils retouché (bouclage) jamais reporté" "$out" "NON reporté à l'unité MCP"
lacks "MCP : bouclage : aucune écriture planifiée" "$out" "copie de"
printf '[Service]\nIPAddressAllow=10.0.0.0/8\n' >"$WORK/munits/d/resolver.conf"
out=$(minst 'nameserver 127.0.0.53\n' 0)
contains "MCP : une plage n'est jamais reportée" "$out" "NON reporté à l'unité MCP"
rm -f "$WORK/munits/d/resolver.conf"
out=$(minst 'nameserver 127.0.0.53\n' 0)
contains "MCP : drop-in MCP retiré quand celui des outils disparaît" "$out" "rm -f -- $WORK/munits/m/resolver.conf"


# --------------------------------------- classes de résolveurs (sécurité)
# Jamais d'adresse de bouclage dans un drop-in : IPAddressAllow= l'emporte sur
# IPAddressDeny= et 127.0.0.1 est le serveur (outils T1).
cls_table=(
    "127.0.0.53|stub" "127.0.0.54|stub" "127.0.0.1|loopback" "127.1.1.1|loopback" "127.255.255.254|loopback" "::1|loopback"
    "::ffff:127.0.0.1|loopback" "::FFFF:7f00:1|loopback" "0:0:0:0:0:0:0:1|loopback" "0.0.0.0|loopback" "::|loopback"
    "100.100.100.100|auto" "10.0.0.2|auto" "172.16.5.5|auto" "192.168.1.1|auto" "fd00::53|auto" "FC00::1|auto"
    "100.101.1.2|confirm" "100.64.0.1|confirm" "fd7a:115c:a1e0::53|confirm" "169.254.169.254|confirm" "fe80::1|confirm"
    "8.8.8.8|none" "172.15.0.1|none" "2001:4860:4860::8888|none"
    "10.0.0.0/8|invalid" "evil.example|invalid" "fe80::1%eth0|invalid" "10.0.0|invalid" "10.0.0.256|invalid" "010.0.0.1|invalid"
    "10.0.0.1/32|invalid" "1:2|invalid" "|invalid" "10.0.0.1x|invalid"
)
for row in "${cls_table[@]}"; do
    addr=${row%%|*}
    want=${row#*|}
    got_d=$(NEO_DIAGNOSE_LIB=1 bash -c 'source "$1"; resolver_class "$2"' _ "$DIAG" "$addr" </dev/null)
    got_i=$(bash -c 'source "$1"; resolver_class "$2"' _ "$LIBI" "$addr" </dev/null)
    [ "$got_d" = "$want" ] && pass "classe : '$addr' -> $want" || fail "classe : '$addr' -> '$got_d' (attendu $want)"
    [ "$got_i" = "$got_d" ] && pass "classe (install) : '$addr' comme diagnose" || fail "classe (install) : '$addr' -> '$got_i' != '$got_d'"
done

for ns in 127.0.0.1 127.1.1.1 ::1 ::ffff:127.0.0.1; do
    out=$(run_dns "nameserver $ns\n")
    contains "diagnose $ns : [manque] bouclage" "$out" "[manque]    résolveur $ns : adresse de bouclage"
    contains "diagnose $ns : instruction systemd-resolved" "$out" "stub 127.0.0.53"
    lacks_re "diagnose $ns : aucune entrée IPAddressAllow" "$out" "IPAddressAllow=[0-9a-fA-F:]"
    lacks "diagnose $ns : pas de systemctl edit" "$out" "systemctl edit"
    out=$(inst "nameserver $ns\n" 1)
    contains "install --allow-resolvers $ns : refus définitif" "$out" "JAMAIS admis"
    lacks "install --allow-resolvers $ns : aucun drop-in" "$out" "écrire"
    lacks_re "install --allow-resolvers $ns : aucune entrée" "$out" "IPAddressAllow=[0-9a-fA-F:]"
done
out=$(inst 'nameserver 127.0.0.1\nnameserver 10.0.0.2\n' 1)
contains "bouclage + privé : le privé seul est planifié" "$out" "IPAddressAllow=10.0.0.2/32"
lacks "bouclage + privé : pas de 127.0.0.1 dans le drop-in" "$out" "IPAddressAllow=127"

for tok in 10.0.0.0/8 evil.example 'fe80::1%eth0' 10.0.0.1/32; do
    out=$(inst "nameserver $tok\n" 1)
    lacks_re "jeton invalide '$tok' : jamais dans un drop-in" "$out" "IPAddressAllow=[0-9a-fA-F:]"
    lacks "jeton invalide '$tok' : aucun drop-in planifié" "$out" "écrire"
    out=$(run_dns "nameserver $tok\n")
    lacks_re "diagnose '$tok' : jamais dans un bloc IPAddressAllow" "$out" "IPAddressAllow=[0-9a-fA-F:]"
done

# Autre nœud du tailnet, lien local : jamais par l'option seule.
for ns in 100.101.1.2 100.64.0.1 fd7a:115c:a1e0::53 169.254.169.254 fe80::1; do
    out=$(inst "nameserver $ns\n" 1)
    contains "install --allow-resolvers $ns : refusé en mode non interactif" "$out" "refusé en mode non interactif"
    lacks "install --allow-resolvers $ns : aucun drop-in" "$out" "écrire"
    out=$(YES=1 inst "nameserver $ns\n" 0)
    lacks "install --yes $ns : aucun drop-in" "$out" "écrire"
done
out=$(inst 'nameserver 10.0.0.2\nnameserver 100.101.1.2\n' 1)
contains "privé + autre nœud tailnet : le privé est planifié" "$out" "IPAddressAllow=10.0.0.2/32"
lacks "privé + autre nœud tailnet : l'autre nœud ne l'est pas" "$out" "100.101.1.2/32"
out=$(run_dns 'nameserver 100.101.1.2\n')
contains "diagnose : autre nœud tailnet exige une confirmation" "$out" "confirmation interactive"
out=$(inst 'nameserver 100.100.100.100\nnameserver fd00::53\n' 1)
contains "MagicDNS + ULA : planifiés avec l'option" "$out" "IPAddressAllow=100.100.100.100/32 IPAddressAllow=fd00::53/128"

if [ "$fails" -gt 0 ]; then
    printf '\n%d vérification(s) en échec.\n' "$fails"
    exit 1
fi
printf '\nTout est bon. Non couvert ici : le pare-feu BPF de systemd (VPS : scripts/verify-isolation.sh, critère 2 et suivants).\n'
