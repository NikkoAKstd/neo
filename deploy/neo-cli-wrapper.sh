#!/bin/sh
# neo-cli-wrapper
# Enveloppeur de la CLI `neo` sur le VPS (installé par deploy/install.sh en /usr/local/bin/neo ;
# le binaire réel est /usr/local/bin/neo-cli). Le marqueur ci-dessus permet à install.sh de ne
# JAMAIS remplacer un autre programme nommé `neo`.
#
# Pourquoi : le service tourne sous l'utilisateur `neo` sur /var/lib/neo (0700). Lancée depuis un
# autre compte, la CLI écrirait dans un autre dossier de données et ne verrait ni les sessions, ni la
# configuration, ni les plugins du serveur. Cet enveloppeur l'exécute donc comme le service :
#   - root : runuser --pty ; un autre compte : sudo (il faut le droit de passer à l'utilisateur neo) ;
#   - TERMINAL SÉPARÉ (pty) : le programme lancé sous un autre utilisateur ne doit pas partager le terminal de
#     l'appelant (injection de frappes TIOCSTI). Avec sudo, c'est `Defaults use_pty` (défaut de Debian/Ubuntu
#     récents et de sudo >= 1.9.14) : à vérifier dans /etc/sudoers si vous l'avez modifié ;
#   - environnement NEUTRE (env -i) : rien du compte appelant ne passe (clés d'API, NEO_ENABLE_PROJECT_PLUGINS…) ;
#   - NEO_HOME pointe sur le dossier du service ; le dossier courant est gardé.
# Les plugins s'installent donc ici avec `neo plugins install`, sous l'utilisateur du service (le code d'un
# plugin ne tourne que dans le démon d'outils isolé, voir docs/fr/contributing/security/threat-model-plugins.md).
#
# Rien de l'environnement de l'appelant ne choisit le binaire, l'utilisateur ou le dossier de données : tout est figé ici.
set -eu
PATH=/usr/sbin:/usr/bin:/sbin:/bin
SERVICE_USER=neo
DATA_DIR=/var/lib/neo
REAL=/usr/local/bin/neo-cli
WRAPPER=/usr/local/bin/neo

if [ ! -x "$REAL" ]; then
    printf 'neo: %s introuvable ; relancer deploy/install.sh\n' "$REAL" >&2
    exit 127
fi

# Environnement minimal, construit ici. TERM et LANG servent à l'éditeur de ligne ; NO_COLOR est un choix d'affichage.
run_real() {
    if [ -n "${NO_COLOR:-}" ]; then
        exec env -i HOME="$DATA_DIR" PATH=/usr/local/bin:/usr/bin:/bin TERM="${TERM:-dumb}" LANG="${LANG:-C.UTF-8}" \
            NO_COLOR=1 NEO_HOME="$DATA_DIR" "$REAL" "$@"
    fi
    exec env -i HOME="$DATA_DIR" PATH=/usr/local/bin:/usr/bin:/bin TERM="${TERM:-dumb}" LANG="${LANG:-C.UTF-8}" \
        NEO_HOME="$DATA_DIR" "$REAL" "$@"
}

# L'ancien nom de la commande, gardé en lien : dit une fois par lancement, au terminal seulement.
case $0 in */hermes | hermes) [ ! -t 2 ] || printf 'hermes s\047appelle maintenant neo : même commande, nouveau nom.\n' >&2 ;; esac

# `neo update` (téléchargement d'une release, puis `sudo ./install.sh update`) s'exécute sous le COMPTE DE
# L'APPELANT : l'utilisateur du service n'a ni sudo ni le droit d'installer. Il ne lit ni ne modifie les données du
# service. Environnement neutre ; GH_TOKEN et NEO_REPO seulement s'ils sont fournis (dépôt privé).
if [ "${1:-}" = update ]; then
    exec env -i HOME="${HOME:-/}" PATH=/usr/local/bin:/usr/bin:/bin TERM="${TERM:-dumb}" LANG="${LANG:-C.UTF-8}" \
        ${GH_TOKEN:+GH_TOKEN="$GH_TOKEN"} ${NEO_REPO:+NEO_REPO="$NEO_REPO"} "$REAL" "$@"
fi

if [ "$(id -un)" = "$SERVICE_USER" ]; then
    run_real "$@"
fi

# Autre compte : on ré-exécute l'enveloppeur INSTALLÉ (chemin figé) sous l'utilisateur du service ; il retombe
# alors dans la branche précédente.
if [ "$(id -u)" -eq 0 ]; then
    # --pty (util-linux >= 2.37) : terminal séparé. Sinon sudo (pty selon sudoers) ; sinon, en dernier recours,
    # une nouvelle session sans terminal de contrôle (setsid -w), qui interdit TIOCSTI mais empêche Ctrl-C
    # d'interrompre un tour en cours (à l'invite, Ctrl-C efface la ligne comme d'habitude).
    if runuser --help 2>&1 | grep -q -- '--pty'; then
        exec runuser --pty -u "$SERVICE_USER" -- "$WRAPPER" "$@"
    fi
    if command -v sudo >/dev/null 2>&1; then
        exec sudo -u "$SERVICE_USER" -H -- "$WRAPPER" "$@"
    fi
    printf "neo: runuser sans --pty et pas de sudo : session sans terminal de contrôle (Ctrl-C n'interrompt pas un tour en cours)\n" >&2
    exec setsid -w runuser -u "$SERVICE_USER" -- "$WRAPPER" "$@"
fi
if command -v sudo >/dev/null 2>&1; then
    exec sudo -u "$SERVICE_USER" -H -- "$WRAPPER" "$@"
fi
printf "neo: sudo est introuvable ; lancer en root ou sous l'utilisateur %s\n" "$SERVICE_USER" >&2
exit 1
