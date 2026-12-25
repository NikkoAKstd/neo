#!/bin/sh
# neo-update
#
# Ce que lance neo-update@.service (root) quand on clique sur « Installer » dans l'interface web : `neo update`, rien
# d'autre. Il ne reçoit RIEN du serveur (ni version, ni dépôt, ni option) : la connexion à la socket est le seul signal.
# Le résultat est écrit dans /run/neo-update/result, que le serveur lit (il est redémarré au milieu) :
#   ligne 1 : `running`, ou le code de sortie ; ligne 2 : la première erreur, s'il y en a une.
set -u
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
STATE=${NEO_UPDATE_STATE:-/run/neo-update}
NEO=${NEO_UPDATE_COMMAND:-/usr/local/bin/neo}

result() { # LIGNE...
    printf '%s\n' "$@" >"$STATE/.result.new" || return 0
    chmod 0644 "$STATE/.result.new"
    mv -f "$STATE/.result.new" "$STATE/result"
}

# Le bloc est lu en entier avant d'être exécuté : la mise à jour remplace ce fichier.
{
    # Celui d'un terminal root : l'installateur crée des dossiers que le serveur doit lire.
    umask 022
    log=$(mktemp "$STATE/.log.XXXXXX") || exit 1
    trap 'rm -f "$log"' EXIT
    trap 'result 1 "la mise à jour a été interrompue"; exit 1' HUP INT TERM
    result running
    # Pas de tube : une lecture interrompue tuerait l'installateur en plein travail.
    "$NEO" update -- --yes </dev/null >"$log" 2>&1
    code=$?
    cat "$log"
    why=
    if [ "$code" != 0 ]; then
        why=$(grep -m1 -E '^(\[ÉCHEC\]|get\.sh:)' "$log" || tail -n1 "$log")
        why=$(printf '%s' "$why" | sed -E 's/^(\[ÉCHEC\]|get\.sh:) *//')
    fi
    result "$code" "$why"
    exit "$code"
}
