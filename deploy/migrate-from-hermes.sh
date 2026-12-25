# shellcheck shell=bash
# Reprise d'un VPS installé sous l'ancien nom (Hermes-rust, jusqu'à 0.61) : tout ce qui s'appelait hermes
# devient neo, sans perdre une session, une clé ni un fichier d'outil. Bibliothèque sourcée par
# deploy/install.sh (elle utilise ses fonctions step, run, ok, die, fstab_edit...) ; à ne pas lancer seule.
#
#   sudo ./install.sh update             reprend l'installation, puis met à jour
#   sudo ./install.sh update --dry-run   montre le plan
#   sudo ./install.sh revert-migration   revient à l'ancienne installation (binaires, unités, base sauvegardés)
#
# Ce qui change de nom : les utilisateurs Linux (uid conservés, donc aucun chown), /var/lib/hermes-*, l'image
# du disque des outils et sa ligne de /etc/fstab, /etc/hermes-rust, les drop-ins des unités, les unités et les
# binaires. L'intérieur du dossier de données (config.yaml, hermes.db) est repris par le serveur à son premier
# démarrage (crates/store/src/legacy.rs), sous son propre utilisateur.
#
# Principes :
#   - rien n'est supprimé : unités, binaires, configuration et base d'avant sont gardés dans $MIG_DIR (root, 0700) ;
#   - chaque étape se déduit de l'état de la machine : interrompue, la reprise se relance telle quelle ;
#   - les conflits (un vrai compte « neo », deux dossiers de données) arrêtent tout AVANT le premier changement ;
#   - les anciens chemins restent en liens symboliques : des venvs, des worktrees git et vos scripts les nomment.
#
# SYS : racine du système (vide ; un dossier temporaire dans scripts/test-migrate-from-hermes.sh).

SYS=${SYS:-}
MIG_DIR=/var/lib/neo-migration
MIG_KEEP=$MIG_DIR/before
MIG_ENABLE=$MIG_DIR/enable
MIGRATED=0

# ancien nouveau dossier (dans /var/lib)
MIG_USERS="hermes:neo:neo hermes-tools:neo-tools:neo-tools hermes-mcp:neo-mcp:neo-mcp hermes-engine:neo-engine:neo-engine"
MIG_DIRS="hermes-rust:neo hermes-mcp:neo-mcp hermes-engine:neo-engine hermes-tools:neo-tools hermes-tools-root:neo-tools-root"
MIG_UNITS="hermes-rust.service hermes-engine.socket hermes-engine.service hermes-mcp.socket hermes-mcp.service
hermes-provisioner.socket hermes-provisioner@.service hermes-tools.socket hermes-tools.service
hermes-tools@.socket hermes-tools@.service hermes-tools-root.socket hermes-tools-root.service"
MIG_BINS="hermes-server hermes-toolrunner hermes-toolprobe hermes-provisioner hermes-provision-profile hermes-cli hermes"
MIG_OLD_WRAPPER_MARK='# hermes-rust-cli-wrapper'

# Nom d'unité, de binaire ou de fichier d'avant -> le nôtre.
mig_new_name() {
    case $1 in
        hermes-rust.*) printf 'neo.%s' "${1#hermes-rust.}" ;;
        hermes) printf 'neo' ;;
        hermes-*) printf 'neo-%s' "${1#hermes-}" ;;
        *) printf '%s' "$1" ;;
    esac
}

# Contenu d'un drop-in : chemins, unités et binaires. Les NOMS de variables HERMES_* restent : le serveur les
# accepte, et config.yaml peut en nommer une (api_key_env).
mig_rewrite() {
    sed -E \
        -e 's#hermes-rust\.service#neo.service#g' \
        -e 's#/(run|etc|var/lib|usr/local/share)/hermes-rust([^A-Za-z0-9_-]|$)#/\1/neo\2#g' \
        -e 's#(^|[^A-Za-z0-9_.-])hermes-(tools|mcp|engine|server|toolrunner|toolprobe|provisioner|provision-profile|cli|p)([^A-Za-z0-9]|$)#\1neo-\2\3#g' \
        -e 's#^(User|Group|SocketUser|SocketGroup)=hermes$#\1=neo#'
}

mig_home() { { getent passwd "$1" 2>/dev/null || true; } | cut -d: -f6; }
mig_real_dir() { [ -d "$1" ] && [ ! -L "$1" ]; }

# Le compte `hermes` n'est le nôtre que par son dossier personnel (hermes-agent peut en créer un du même nom).
mig_user_is_old() { # UTILISATEUR
    case $(mig_home "$1") in /var/lib/hermes-*) return 0 ;; *) return 1 ;; esac
}

# Démons de profil : hermes-p-NOM.
mig_profile_users() { # PRÉFIXE RACINE
    getent passwd | awk -F: -v p="$1" -v h="$2/profiles/" 'index($1, p) == 1 && index($6, h) == 1 { print $1 }'
}

mig_present() {
    local e
    [ ! -e "$SYS$UNIT_DIR/hermes-rust.service" ] || return 0
    for e in $MIG_DIRS; do
        if mig_real_dir "$SYS/var/lib/${e%%:*}"; then return 0; fi
    done
    for e in $MIG_USERS; do
        if mig_user_is_old "${e%%:*}"; then return 0; fi
    done
    [ -n "$(mig_profile_users hermes-p- /var/lib/hermes-tools)" ]
}

# Un compte `neo` qui n'est pas celui du service (quelqu'un dont c'est le prénom, par exemple) : le serveur
# tournerait sous l'identité d'une personne. Vérifié à chaque install et update, reprise ou non.
guard_service_users() {
    local e u home
    for e in $MIG_USERS; do
        u=${e#*:}
        u=${u%%:*}
        home=$(mig_home "$u")
        case $home in
            '' | "/var/lib/${e##*:}" | "/var/lib/${e##*:}/") ;;
            *) die "un compte « $u » existe déjà ($home) et n'est pas celui du service : rien n'a été changé. Le renommer (usermod -l), puis relancer" ;;
        esac
    done
}

mig_checks() {
    local e old new u
    for e in $MIG_DIRS; do
        old=/var/lib/${e%%:*}
        new=/var/lib/${e#*:}
        mig_real_dir "$SYS$old" || continue
        if [ -L "$SYS$new" ]; then die "$new est un lien symbolique : rien n'a été changé. L'examiner, le retirer, puis relancer"; fi
        if [ -d "$SYS$new" ] && [ -n "$(ls -A "$SYS$new" 2>/dev/null)" ]; then
            die "$old et $new existent tous les deux et $new n'est pas vide : rien n'a été changé. Garder l'un des deux, puis relancer"
        fi
        if [ -z "$SYS" ] && mountpoint -q "$old" && [ -z "$(fstab_entry_for "$old")" ]; then
            die "$old est un montage absent de $FSTAB (unité .mount ?) : le monter sur $new vous-même, puis relancer"
        fi
    done
    for e in $MIG_USERS; do
        old=${e%%:*}
        u=${e#*:}
        u=${u%%:*}
        if mig_user_is_old "$old" && getent passwd "$u" >/dev/null 2>&1; then
            die "les comptes $old et $u existent tous les deux : rien n'a été changé. Supprimer celui qui ne sert pas, puis relancer"
        fi
    done
}

# Processus restants d'un utilisateur : usermod refuserait, et une CLI ouverte écrit dans la base.
mig_busy() { # UTILISATEUR...
    local u
    for u in "$@"; do
        if getent passwd "$u" >/dev/null 2>&1; then
            ps -o pid=,user:20=,args= -u "$(id -u "$u")" 2>/dev/null || true
        fi
    done
}

mig_note_enabled() { # UNITÉ : à réactiver sous son nouveau nom
    local new
    new=$(mig_new_name "$1")
    grep -qxF "$new" "$SYS$MIG_ENABLE" 2>/dev/null || printf '%s\n' "$new" >>"$SYS$MIG_ENABLE"
}

mig_stop() {
    local u p units=""
    for u in $MIG_UNITS; do
        case $u in *@.*) continue ;; esac
        [ -e "$SYS$UNIT_DIR/$u" ] || continue
        units="$units $u"
    done
    for p in $(mig_profile_users hermes-p- /var/lib/hermes-tools); do
        units="$units hermes-tools@${p#hermes-p-}.socket hermes-tools@${p#hermes-p-}.service"
    done
    [ -n "$units" ] || return 0
    if [ "$DRY" = 1 ]; then
        plan "arrêter et désactiver :$units"
        return 0
    fi
    local was=""
    for u in $units; do
        if systemctl is-enabled --quiet "$u" 2>/dev/null; then mig_note_enabled "$u"; fi
        if systemctl is-active --quiet "$u" 2>/dev/null; then was="$was $u"; fi
    done
    # Les sockets d'abord : une connexion relancerait le démon qu'on vient d'arrêter.
    # shellcheck disable=SC2086
    systemctl stop $(printf '%s\n' $units | grep '\.socket$') $(printf '%s\n' $units | grep '\.service$') 'hermes-provisioner@*.service' ||
        die "arrêt des anciens services impossible : rien n'a été déplacé (systemctl status hermes-rust)"
    local left
    # shellcheck disable=SC2046
    left=$(mig_busy hermes hermes-tools hermes-mcp hermes-engine $(mig_profile_users hermes-p- /var/lib/hermes-tools))
    if [ -n "$left" ]; then
        # shellcheck disable=SC2086
        [ -z "$was" ] || systemctl start $was || true
        printf '%s\n' "$left" >&2
        die "ces processus tournent encore sous les anciens comptes (une CLI hermes ouverte ?) : les fermer, puis relancer. Rien n'a été déplacé, les anciens services sont relancés"
    fi
    # shellcheck disable=SC2086
    systemctl disable $units >/dev/null 2>&1 || true
    ok "anciens services arrêtés"
}

# La base et la config d'avant : la nouvelle version migre le schéma, sans retour possible autrement.
mig_backup_data() {
    local src=/var/lib/hermes-rust f need avail
    mig_real_dir "$SYS$src" || return 0
    if [ "$DRY" = 1 ]; then
        plan "copier hermes.db et config.yaml dans $MIG_KEEP/data (pour revert-migration)"
        return 0
    fi
    [ ! -e "$SYS$MIG_KEEP/data/.complete" ] || return 0
    install -d -m 0700 "$SYS$MIG_KEEP/data"
    need=$({ du -cB1 "$SYS$src"/hermes.db* 2>/dev/null || true; } | tail -n 1 | cut -f1)
    avail=$(df -B1 --output=avail "$SYS$MIG_DIR" | tail -n 1 | tr -d ' ')
    if [ "${need:-0}" -gt $((avail / 2)) ]; then
        die "pas assez de place pour copier la base avant la reprise ($need octets, $avail libres sur le disque de $MIG_DIR) : libérer de la place, puis relancer (les anciens services sont arrêtés : systemctl start hermes-rust pour les relancer en attendant)"
    fi
    for f in hermes.db hermes.db-wal hermes.db-shm config.yaml; do
        # Lu par le compte du service, jamais par root : un lien symbolique planté là ne mène nulle part de plus.
        if mig_as hermes test -f "$SYS$src/$f"; then
            mig_as hermes cat -- "$SYS$src/$f" >"$SYS$MIG_KEEP/data/$f" ||
                die "copie de $src/$f impossible : rien n'a été déplacé"
        fi
    done
    touch "$SYS$MIG_KEEP/data/.complete"
    ok "base et configuration d'avant copiées dans $MIG_KEEP/data"
}

mig_as() { # UTILISATEUR COMMANDE...
    local u=$1
    shift
    if [ -n "$SYS" ]; then "$@"; else (cd / && setsid -w runuser -u "$u" -- "$@" </dev/null); fi
}

mig_rename_user() { # ANCIEN NOUVEAU DOSSIER LIBELLÉ
    if getent passwd "$1" >/dev/null 2>&1; then
        run usermod -l "$2" -d "$3" -c "$4" "$1" || die "le compte $1 n'a pas pu être renommé en $2"
    fi
    if getent group "$1" >/dev/null 2>&1 && ! getent group "$2" >/dev/null 2>&1; then
        run groupmod -n "$2" "$1" || die "le groupe $1 n'a pas pu être renommé en $2"
    fi
}

mig_users() {
    local e old new p
    for e in $MIG_USERS; do
        old=${e%%:*}
        new=${e#*:}
        new=${new%%:*}
        # Compte déjà renommé (reprise interrompue) : il reste peut-être le groupe.
        if mig_user_is_old "$old" || { ! getent passwd "$old" >/dev/null 2>&1 && getent group "$old" >/dev/null 2>&1; }; then
            mig_rename_user "$old" "$new" "/var/lib/${e##*:}" "$new service account"
        fi
    done
    for p in $(mig_profile_users hermes-p- /var/lib/hermes-tools); do
        e=${p#hermes-p-}
        mig_rename_user "$p" "neo-p-$e" "/var/lib/neo-tools/profiles/$e" "neo tool daemon of profile $e"
    done
    okr "comptes renommés (mêmes uid : aucun fichier à réattribuer)"
}

# Déplace /var/lib/ANCIEN en /var/lib/NOUVEAU, avec sa ligne de fstab s'il est monté ; l'ancien chemin reste en lien.
mig_move_dir() { # ANCIEN NOUVEAU
    local old=/var/lib/$1 new=/var/lib/$2 src nsrc
    src=$(fstab_entry_for "$old")
    if [ -n "$src" ]; then
        nsrc=$src
        [ "$src" != "$old.img" ] || nsrc=$new.img
        if [ -z "$SYS" ] && [ "$DRY" != 1 ] && mountpoint -q "$old"; then
            umount "$old" || die "démontage de $old impossible (un processus l'utilise ? fuser -vm $old) : relancer ensuite, la reprise continue où elle s'est arrêtée"
        fi
        if [ "$nsrc" != "$src" ] && [ -f "$SYS$src" ] && [ ! -e "$SYS$nsrc" ]; then
            run mv -n -- "$SYS$src" "$SYS$nsrc"
        fi
    fi
    if mig_real_dir "$SYS$old"; then
        if [ -d "$SYS$new" ]; then run rmdir -- "$SYS$new"; fi
        run mv -T -- "$SYS$old" "$SYS$new"
        run ln -s -- "$2" "$SYS$old"
        okr "$old est devenu $new (l'ancien chemin reste, en lien)"
    fi
    if [ -n "$src" ]; then
        # Après le déplacement : findmnt --verify refuse un point de montage qui n'existe pas encore.
        if [ "$DRY" = 1 ]; then
            plan "$FSTAB : $src $old devient $nsrc $new (sauvegarde horodatée, validation findmnt --verify, remplacement atomique)"
        else
            fstab_edit replace "$src" "$old" "$nsrc" "$new" || die "modification de $FSTAB refusée : inchangé. Relancer après l'avoir corrigé"
        fi
        run systemctl daemon-reload
        if [ -z "$SYS" ]; then run mount "$new" || die "montage de $new impossible : voir $FSTAB, puis relancer"; fi
        okr "$new monté"
    fi
}

mig_etc() {
    if mig_real_dir "$SYS/etc/hermes-rust"; then
        if [ -d "$SYS/etc/neo" ]; then
            run cp -an -- "$SYS/etc/hermes-rust/." "$SYS/etc/neo/"
            run mv -T -- "$SYS/etc/hermes-rust" "$SYS$MIG_KEEP/etc-hermes-rust"
        else
            run mv -T -- "$SYS/etc/hermes-rust" "$SYS/etc/neo"
        fi
        okr "/etc/hermes-rust est devenu /etc/neo"
    fi
    if [ -f "$SYS/etc/hermes-rust.env" ] && [ ! -e "$SYS/etc/neo.env" ]; then
        run mv -- "$SYS/etc/hermes-rust.env" "$SYS/etc/neo.env"
        okr "/etc/hermes-rust.env est devenu /etc/neo.env"
    fi
    if mig_real_dir "$SYS/usr/local/share/hermes-rust" && [ ! -e "$SYS/usr/local/share/neo" ]; then
        run mv -T -- "$SYS/usr/local/share/hermes-rust" "$SYS/usr/local/share/neo"
    fi
    # Laissé en place, il recréerait le compte hermes au prochain démarrage.
    if [ -f "$SYS$SYSUSERS_DIR/hermes-rust.conf" ]; then
        run mv -- "$SYS$SYSUSERS_DIR/hermes-rust.conf" "$SYS$MIG_KEEP/hermes-rust.conf"
    fi
}

mig_units() {
    local d f new
    for d in "$SYS$UNIT_DIR"/hermes-*.d; do
        [ -d "$d" ] || continue
        new=$(mig_new_name "${d##*/}")
        if [ "$DRY" = 1 ]; then
            plan "réglages ${d##*/} repris dans $new"
            continue
        fi
        install -d -m 0755 "$SYS$UNIT_DIR/$new"
        for f in "$d"/*.conf; do
            [ -f "$f" ] || continue
            [ -e "$SYS$UNIT_DIR/$new/${f##*/}" ] || mig_rewrite <"$f" >"$SYS$UNIT_DIR/$new/${f##*/}"
        done
        rm -rf -- "$SYS$MIG_KEEP/units/${d##*/}"
        mv -T -- "$d" "$SYS$MIG_KEEP/units/${d##*/}"
        ok "réglages ${d##*/} repris dans $new"
    done
    for f in $MIG_UNITS; do
        # Dernière étape à toucher hermes-rust.service : sa présence dit que la reprise n'est pas finie.
        [ "$f" != hermes-rust.service ] || continue
        [ -e "$SYS$UNIT_DIR/$f" ] || continue
        run mv -- "$SYS$UNIT_DIR/$f" "$SYS$MIG_KEEP/units/$f"
    done
    UNITS_CHANGED=1
}

mig_binaries() {
    local b f
    for b in $MIG_BINS; do
        f=$SYS$INST_BIN/$b
        [ -f "$f" ] && [ ! -L "$f" ] || continue
        # Un autre programme nommé hermes (hermes-agent) reste à sa place.
        if [ "$b" = hermes ] && ! grep -qxF "$MIG_OLD_WRAPPER_MARK" "$f" 2>/dev/null; then continue; fi
        run mv -- "$f" "$SYS$MIG_KEEP/bin/$b"
        run rm -f -- "$f.prev" "$f.new"
    done
    # Vos scripts et vos habitudes : `hermes` lance neo. À retirer quand vous voulez.
    if [ ! -e "$SYS$INST_BIN/hermes" ] && [ ! -L "$SYS$INST_BIN/hermes" ]; then
        run ln -s -- neo "$SYS$INST_BIN/hermes"
        okr "$INST_BIN/hermes reste, en lien vers neo"
    fi
}

# Ce que ce script ne réécrit pas à votre place.
mig_leftovers() {
    local found
    found=$(grep -rlsE 'hermes-(rust|tools|mcp|engine|server|toolrunner)|/usr/local/bin/hermes' \
        "$SYS$UNIT_DIR" "$SYS"/etc/sudoers "$SYS"/etc/sudoers.d "$SYS"/etc/cron* "$SYS"/etc/nginx "$SYS"/etc/caddy \
        "$SYS"/etc/logrotate.d "$SYS"/var/spool/cron 2>/dev/null || true)
    [ -n "$found" ] || return 0
    warn "ces fichiers nomment encore l'ancienne installation, à relire vous-même :"
    printf '%s\n' "$found" | while IFS= read -r f; do info "$f"; done
}

step_migrate() {
    mig_present || return 0
    step "Reprise de l'installation Hermes-rust (tout devient neo)"
    mig_checks
    if [ "$DRY" != 1 ]; then
        install -d -m 0700 "$SYS$MIG_DIR" "$SYS$MIG_KEEP"
        install -d -m 0700 "$SYS$MIG_KEEP/units" "$SYS$MIG_KEEP/bin"
        info "interrompue, la reprise continue en relançant la même commande"
    fi
    mig_stop
    mig_backup_data
    mig_users
    local e
    for e in $MIG_DIRS; do mig_move_dir "${e%%:*}" "${e#*:}"; done
    mig_etc
    mig_units
    mig_binaries
    if [ -e "$SYS$UNIT_DIR/hermes-rust.service" ]; then
        run mv -- "$SYS$UNIT_DIR/hermes-rust.service" "$SYS$MIG_KEEP/units/hermes-rust.service"
    fi
    run systemctl daemon-reload
    mig_leftovers
    MIGRATED=1
    okr "installation reprise ; l'état d'avant est dans $MIG_KEEP (retour arrière : sudo ./install.sh revert-migration)"
}

# Après la pose des nouvelles unités : ce qui était activé l'est de nouveau (démons de profil, harnais,
# provisionnement). Le trio principal est activé par le reste de install.sh.
step_migrate_enable() {
    [ -s "$SYS$MIG_ENABLE" ] || return 0
    local u
    while IFS= read -r u; do
        case $u in
            neo.service | neo-tools.s* | neo-mcp.s*) continue ;;
            neo-tools-root.*) warn "$u : unité facultative non installée par ce script ; la recopier depuis deploy/ (docs/fr/contributing/security/root-tools.md)" ;;
            *) run systemctl enable --now "$u" || warn "$u n'a pas pu être réactivé : systemctl status $u" ;;
        esac
    done <"$SYS$MIG_ENABLE"
    [ "$DRY" = 1 ] || mv -- "$SYS$MIG_ENABLE" "$SYS$MIG_ENABLE.done"
}

# ------------------------------------------------------------ retour arrière
step_revert_migration() {
    step "Retour à l'installation Hermes-rust d'avant la reprise"
    [ -f "$SYS$MIG_KEEP/units/hermes-rust.service" ] || die "aucune reprise à annuler ($MIG_KEEP est vide)"
    info "les sessions et les réglages créés depuis la reprise restent dans neo.db et config.yaml.neo, mais l'ancienne version ne les verra pas"
    [ "$DRY" = 1 ] || ask "Arrêter neo et remettre l'ancienne installation ?" || die "annulé"
    local e u p f units=""
    for u in neo-update.socket neo.service neo-engine.socket neo-engine.service neo-mcp.socket neo-mcp.service neo-provisioner.socket neo-tools.socket neo-tools.service; do
        [ ! -e "$SYS$UNIT_DIR/$u" ] || units="$units $u"
    done
    for p in $(mig_profile_users neo-p- /var/lib/neo-tools); do
        units="$units neo-tools@${p#neo-p-}.socket neo-tools@${p#neo-p-}.service"
    done
    if [ -n "$units" ]; then
        # shellcheck disable=SC2086
        run systemctl disable --now $units || true
    fi
    for e in $MIG_USERS; do
        u=${e#*:}
        u=${u%%:*}
        p=$(printf '%s\n' $MIG_DIRS | awk -F: -v n="${e##*:}" '$2 == n { print $1 }')
        [ "$(mig_home "$u")" != "/var/lib/${e##*:}" ] || mig_rename_user "$u" "${e%%:*}" "/var/lib/$p" "hermes-rust service account"
    done
    for p in $(mig_profile_users neo-p- /var/lib/neo-tools); do
        e=${p#neo-p-}
        mig_rename_user "$p" "hermes-p-$e" "/var/lib/hermes-tools/profiles/$e" "hermes tool daemon of profile $e"
    done
    for e in $MIG_DIRS; do
        [ ! -L "$SYS/var/lib/${e%%:*}" ] || run rm -f -- "$SYS/var/lib/${e%%:*}"
        mig_move_dir "${e#*:}" "${e%%:*}"
        [ ! -L "$SYS/var/lib/${e#*:}" ] || run rm -f -- "$SYS/var/lib/${e#*:}"
    done
    if [ -d "$SYS/etc/neo" ]; then
        if [ -d "$SYS$MIG_KEEP/etc-hermes-rust" ]; then
            run mv -T -- "$SYS$MIG_KEEP/etc-hermes-rust" "$SYS/etc/hermes-rust"
        else
            run mv -T -- "$SYS/etc/neo" "$SYS/etc/hermes-rust"
        fi
    fi
    [ ! -f "$SYS/etc/neo.env" ] || run mv -- "$SYS/etc/neo.env" "$SYS/etc/hermes-rust.env"
    [ ! -d "$SYS/usr/local/share/neo" ] || run mv -T -- "$SYS/usr/local/share/neo" "$SYS/usr/local/share/hermes-rust"
    [ ! -f "$SYS$MIG_KEEP/hermes-rust.conf" ] || run mv -- "$SYS$MIG_KEEP/hermes-rust.conf" "$SYS$SYSUSERS_DIR/hermes-rust.conf"
    run rm -f -- "$SYS$SYSUSERS_DIR/neo.conf"
    for u in $UNITS $TEMPLATE_UNITS $PROVISIONER_UNITS; do run rm -f -- "$SYS$UNIT_DIR/$u"; done
    run rm -rf -- "$SYS$MIG_DIR/neo-dropins"
    run install -d -m 0700 "$SYS$MIG_DIR/neo-dropins"
    for f in "$SYS$UNIT_DIR"/neo.service.d "$SYS$UNIT_DIR"/neo-*.d; do
        [ ! -d "$f" ] || run mv -- "$f" "$SYS$MIG_DIR/neo-dropins/"
    done
    for f in $BINARIES $PROVISIONER_BIN $PROVISION_DST $CLI_REAL; do run rm -f -- "$SYS$INST_BIN/$f" "$SYS$INST_BIN/$f.prev"; done
    if grep -qxF "$CLI_WRAPPER_MARK" "$SYS$INST_BIN/$CLI_WRAPPER" 2>/dev/null; then run rm -f -- "$SYS$INST_BIN/$CLI_WRAPPER"; fi
    [ ! -L "$SYS$INST_BIN/hermes" ] || run rm -f -- "$SYS$INST_BIN/hermes"
    for f in "$SYS$MIG_KEEP"/bin/*; do [ ! -f "$f" ] || run mv -- "$f" "$SYS$INST_BIN/${f##*/}"; done
    # Base et config : celles de neo sont mises de côté, celles d'avant remises, sous l'utilisateur du service.
    local data=$SYS/var/lib/hermes-rust
    if [ "$DRY" = 1 ]; then
        plan "remettre hermes.db et config.yaml d'avant ; ceux de neo restent (neo.db, config.yaml.neo)"
    else
        for f in config.yaml hermes.db hermes.db-wal hermes.db-shm; do
            [ -f "$SYS$MIG_KEEP/data/$f" ] || continue
            if [ "$f" = config.yaml ]; then mig_as hermes cp -p -- "$data/config.yaml" "$data/config.yaml.neo" || true; fi
            if [ -n "$SYS" ]; then
                cat -- "$SYS$MIG_KEEP/data/$f" >"$data/$f"
            else
                (cd / && setsid -w runuser -u hermes -- sh -c 'umask 077; cat >"$1"' sh "$data/$f") <"$SYS$MIG_KEEP/data/$f" ||
                    die "remise de $f impossible : la copie est dans $MIG_KEEP/data"
            fi
        done
        # Les marqueurs de profil.
        # shellcheck disable=SC2016
        mig_as hermes sh -c 'for f in "$1"/profiles/*/profile.yaml; do [ ! -f "$f" ] || sed -i "s/neo-bots:/hermes-bots:/" "$f"; done' sh "$data"
    fi
    # hermes-rust.service en dernier : tant qu'il est dans la copie, le retour arrière peut être relancé.
    for f in "$SYS$MIG_KEEP"/units/*; do
        [ -e "$f" ] && [ "${f##*/}" != hermes-rust.service ] || continue
        run mv -T -- "$f" "$SYS$UNIT_DIR/${f##*/}"
    done
    run mv -- "$SYS$MIG_KEEP/units/hermes-rust.service" "$SYS$UNIT_DIR/hermes-rust.service"
    run systemctl daemon-reload
    [ -f "$SYS$MIG_ENABLE.done" ] || [ ! -f "$SYS$MIG_ENABLE" ] || run mv -- "$SYS$MIG_ENABLE" "$SYS$MIG_ENABLE.done"
    if [ -f "$SYS$MIG_ENABLE.done" ]; then
        while IFS= read -r u; do
            case $u in neo.service) u=hermes-rust.service ;; *) u=hermes-${u#neo-} ;; esac
            run systemctl enable --now "$u" || warn "$u n'a pas redémarré : systemctl status $u"
        done <"$SYS$MIG_ENABLE.done"
        run rm -f -- "$SYS$MIG_ENABLE.done"
    fi
    run rm -rf -- "$SYS$MIG_KEEP/data"
    okr "ancienne installation remise ; pour rester dessus, ne pas lancer hermes update"
}
