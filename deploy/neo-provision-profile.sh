#!/usr/bin/env bash
# neo-provision-profile
# Provisions (or removes) the tool daemon of one neo profile: a Linux user of its own, its
# private directory, and the systemd socket that starts its daemon on demand.
# Design: docs/fr/contributing/notes/workspaces.md (architecture A: one daemon per profile).
#
#   sudo neo-provision-profile <name>            create user, directory, enable the socket
#   sudo neo-provision-profile --remove <name>   stop, disable, delete the directory and the user
#   sudo neo-provision-profile --disable <name>  stop and disable the socket (keeps user and files)
#   neo-provision-profile --list                 the provisioned profiles
#
# Needs deploy/neo-tools@.service and neo-tools@.socket installed in /etc/systemd/system,
# the bounded filesystem mounted on /var/lib/neo-tools (see neo-tools.service), and
# `tools.profile_socket: /run/neo-tools/{profile}.sock` in the server's config.yaml.
# The profile `default` is NOT provisioned here: it keeps using the single daemon of
# `tools.socket` (neo-tools.service).
#
# Root only. Idempotent. Never reads a profile's files.
set -euo pipefail

BASE=/var/lib/neo-tools
PROFILES="$BASE/profiles"
PREFIX=neo-p-
# Dossiers sous /home (install.sh --agent-homes) ; absent ou éteint : sans effet.
HOMES=/usr/local/bin/neo-agent-homes

die() { echo "neo-provision-profile: $*" >&2; exit 1; }

valid_name() {
  # Same alphabet as the profile ids; at most 20 characters so that `neo-p-<name>` fits the 32
  # of a Linux user name.
  [[ "$1" =~ ^[a-z0-9][a-z0-9_-]{0,19}$ ]] || return 1
  [[ "$1" != default ]]
}

need_root() { [[ $EUID -eq 0 ]] || die "run as root (sudo)"; }

# The profile user must TRAVERSE the bounded filesystem's root to reach its own directory
# ($BASE/profiles/<name>, 0700 to it): mode 0711 (no listing, nothing else readable: lost+found, shared,
# workspaces and .ssh stay 0700 neo-tools). With 0700 neo-tools@<name>.service fails at start
# (WorkingDirectory: Permission denied) and restarts in a loop. install.sh keeps 0711 while a profile is
# provisioned (tools_mnt_mode); only the strict 0700 is ever relaxed, never another mode.
open_base() {
  if [[ "$(stat -c %a "$BASE")" == 700 ]]; then chmod 0711 "$BASE"; fi
}
# After the last profile is removed the base goes back to 0700 (same rule as install.sh).
close_base_if_unused() {
  if [[ -z "$(ls -A "$PROFILES" 2>/dev/null || true)" && "$(stat -c '%U %a' "$BASE")" == "neo-tools 711" ]]; then
    chmod 0700 "$BASE"
  fi
}

case "${1:-}" in
  --list)
    ls -1 "$PROFILES" 2>/dev/null || true
    exit 0
    ;;
  --disable)
    need_root
    name="${2:-}"
    valid_name "$name" || die "invalid profile name '$name' (a-z 0-9 _ -, at most 20, not 'default')"
    # Nothing is deleted: the user, its directory and its files stay (use --remove for that).
    systemctl disable --now "neo-tools@$name.socket" 2>/dev/null || true
    systemctl stop "neo-tools@$name.service" 2>/dev/null || true
    echo "profile $name: tool daemon disabled (user and files kept)"
    exit 0
    ;;
  --remove)
    need_root
    name="${2:-}"
    valid_name "$name" || die "invalid profile name '$name' (a-z 0-9 _ -, at most 20, not 'default')"
    systemctl disable --now "neo-tools@$name.socket" 2>/dev/null || true
    systemctl stop "neo-tools@$name.service" 2>/dev/null || true
    if [[ -x $HOMES ]]; then "$HOMES" remove "$name" || echo "neo-provision-profile: /home/$PREFIX$name not removed" >&2; fi
    # One directory, named exactly, never a pattern; stays on the bounded filesystem.
    rm -rf --one-file-system -- "${PROFILES:?}/$name"
    if id "$PREFIX$name" >/dev/null 2>&1; then userdel "$PREFIX$name"; fi
    close_base_if_unused
    echo "profile $name: tool daemon removed"
    exit 0
    ;;
  ""|-h|--help)
    sed -n '2,16p' "$0"
    exit 0
    ;;
  -*)
    die "unknown option $1"
    ;;
esac

need_root
name="$1"
valid_name "$name" || die "invalid profile name '$name' (a-z 0-9 _ -, at most 20, not 'default')"
mountpoint -q "$BASE" || die "$BASE is not the bounded filesystem (see neo-tools.service): refusing"
[[ -f /etc/systemd/system/neo-tools@.service && -f /etc/systemd/system/neo-tools@.socket ]] \
  || die "install deploy/neo-tools@.service and neo-tools@.socket in /etc/systemd/system first"

user="$PREFIX$name"
if id "$user" >/dev/null 2>&1; then
  # An existing user of that name must be one of ours (no login shell, home = its profile directory);
  # never take over another account's name.
  entry=$(getent passwd "$user")
  [[ "$entry" == *":$PROFILES/$name:"* && "$entry" =~ /(nologin|false)$ ]] \
    || die "user $user exists and is not a neo profile user: refusing"
else
  # System user and group of its own, in no other group (modèle de menace des outils, T2): nothing but its own files.
  useradd --system --user-group --no-create-home --home-dir "$PROFILES/$name" \
    --shell /usr/sbin/nologin --comment "neo tool daemon of profile $name" "$user"
fi
# The share folder (neo-share-setup), when there is one, is read through the group of the agents' accounts.
if getent group neo-share >/dev/null; then usermod -a -G neo-share "$user"; fi
# The parent is root's and traversable (0711): a user can reach its own directory, list nothing.
open_base
install -d -m 0711 -o root -g root "$PROFILES"
install -d -m 0700 -o "$user" -g "$user" "$PROFILES/$name"
systemctl daemon-reload
# The view of the folder in /home; a failure there must not cost the agent its tools.
if [[ -x $HOMES ]]; then "$HOMES" add "$name" || echo "neo-provision-profile: /home/$user not shown (the agent works anyway)" >&2; fi
systemctl enable --now "neo-tools@$name.socket"
echo "profile $name: tool daemon provisioned (user $user, socket /run/neo-tools/$name.sock)"
