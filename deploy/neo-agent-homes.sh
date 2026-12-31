#!/usr/bin/env bash
# neo-agent-homes
# Gives each neo agent a home folder under /home, like a human user:
#
#   /home/neo          the default agent (shared tool daemon)
#   /home/neo-p-NAME   the agent NAME, when it has its own tool daemon
#
# The files stay on the bounded filesystem of /var/lib/neo-tools. Each tool daemon sees its folder
# at the /home path, and nothing else of /home (ProtectHome=tmpfs + BindPaths=). The person named
# here sees the same folders READ-ONLY, through a bindfs mount: the daemon creates its folders
# 0700, so ACLs and groups would give nothing, and the view changes no mode and no owner.
#
#   neo-agent-homes enable USER   turn on, readable by USER (idempotent)
#   neo-agent-homes add NAME      the folder of a newly provisioned agent
#   neo-agent-homes remove NAME   remove the folder of an agent (the view only: no file is deleted)
#   neo-agent-homes disable       back to /var/lib/neo-tools only (no file is deleted)
#   neo-agent-homes status        who reads the folders (empty: turned off)
#
# Root only. `NEO_HOMES_ROOT` prefixes /etc, /home and /var: for the tests only.
set -euo pipefail

R=${NEO_HOMES_ROOT:-}
BASE=/var/lib/neo-tools
UNIT_DIR=$R/etc/systemd/system
MARKER=$R/etc/neo/agent-homes
DROPIN=agent-homes.conf
MARK='# neo-agent-homes'

die() { echo "neo-agent-homes: $*" >&2; exit 1; }
need_root() { [[ -n $R || $EUID -eq 0 ]] || die "run as root (sudo)"; }
valid_name() { [[ "$1" =~ ^[a-z0-9][a-z0-9_-]{0,19}$ && "$1" != default ]]; }
reader() { [[ -f $MARKER ]] && head -n 1 "$MARKER" || true; }
unit_of() { systemd-escape -p --suffix=mount "$1"; }
provisioned() { ls -1 "$R$BASE/profiles" 2>/dev/null || true; }

# A folder of /home is taken only if it is absent, empty, or already one of our views.
check_free() { # PATH
  local p=$1
  [[ ! -L $R$p ]] || die "$p is a symbolic link: refusing"
  [[ -e $R$p ]] || return 0
  [[ -f $UNIT_DIR/$(unit_of "$p") ]] && return 0
  [[ -d $R$p && -z "$(ls -A "$R$p")" ]] || die "$p already exists and is not empty (a person's account?): refusing"
}

write_view() { # SOURCE TARGET USER
  local group
  group=$(id -gn "$3")
  cat >"$UNIT_DIR/$(unit_of "$2")" <<EOF
$MARK
[Unit]
Description=neo: read-only view of an agent's files for $3
RequiresMountsFor=$BASE

[Mount]
What=$1
Where=$2
Type=fuse.bindfs
Options=ro,nosuid,nodev,force-user=$3,force-group=$group,perms=u=rX:go=

[Install]
WantedBy=multi-user.target
EOF
}

# The daemon's unit, with its workspaces moved to the /home path: the unit's own ExecStart= line,
# only the --workspaces value changed.
write_dropin() { # UNIT SOURCE TARGET
  local unit=$1 line new
  line=$(sed -n 's/^ExecStart=//p' "$UNIT_DIR/$unit" | head -n 1)
  [[ -n $line ]] || die "$unit: no ExecStart= line"
  new=$(printf '%s' "$line" | sed -E "s|(--workspaces )[^ ]+|\1$3|")
  [[ $new != "$line" ]] || die "$unit: ExecStart= has no --workspaces"
  mkdir -p "$UNIT_DIR/$unit.d"
  cat >"$UNIT_DIR/$unit.d/$DROPIN" <<EOF
$MARK
[Service]
ProtectHome=tmpfs
BindPaths=$2:$3
ExecStart=
ExecStart=$new
EOF
}

add_view() { # SOURCE TARGET USER
  check_free "$2"
  write_view "$1" "$2" "$3"
  systemctl daemon-reload
  systemctl enable --now "$(unit_of "$2")"
}

drop_view() { # TARGET
  local u
  u=$(unit_of "$1")
  [[ -f $UNIT_DIR/$u ]] && grep -qxF "$MARK" "$UNIT_DIR/$u" || return 0
  systemctl disable --now "$u"
  rm -f -- "$UNIT_DIR/$u"
  # Empty once unmounted; anything else stays.
  rmdir -- "$R$1" 2>/dev/null || true
}

case "${1:-}" in
  status)
    reader
    ;;
  enable)
    need_root
    user=${2:-}
    [[ $user =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || die "invalid user name '$user'"
    [[ $user != neo && $user != neo-* ]] || die "'$user' is an account of neo, not a person"
    id "$user" >/dev/null 2>&1 || die "no user '$user' on this machine"
    command -v bindfs >/dev/null 2>&1 || die "bindfs is missing: sudo apt-get install bindfs"
    check_free /home/neo
    for name in $(provisioned); do check_free "/home/neo-p-$name"; done
    mkdir -p "$(dirname "$MARKER")"
    [[ -d $R$BASE/workspaces ]] || install -d -m 0700 -o neo-tools -g neo-tools "$R$BASE/workspaces"
    printf '%s\n' "$user" >"$MARKER"
    write_dropin neo-tools.service "$BASE/workspaces" /home/neo
    write_dropin neo-tools@.service "$BASE/profiles/%i" /home/neo-p-%i
    add_view "$BASE/workspaces" /home/neo "$user"
    for name in $(provisioned); do add_view "$BASE/profiles/$name" "/home/neo-p-$name" "$user"; done
    echo "agent folders under /home, readable by $user. Restart the tool daemons to apply."
    ;;
  add)
    need_root
    name=${2:-}
    valid_name "$name" || die "invalid profile name '$name'"
    user=$(reader)
    [[ -n $user ]] || exit 0
    add_view "$BASE/profiles/$name" "/home/neo-p-$name" "$user"
    ;;
  remove)
    need_root
    name=${2:-}
    valid_name "$name" || die "invalid profile name '$name'"
    drop_view "/home/neo-p-$name"
    systemctl daemon-reload
    ;;
  disable)
    need_root
    drop_view /home/neo
    for u in "$UNIT_DIR"/home-neo\\x2dp\\x2d*.mount; do
      [[ -f $u ]] || continue
      where=$(sed -n 's/^Where=//p' "$u" | head -n 1)
      [[ $where == /home/neo-p-* ]] && drop_view "$where"
    done
    for unit in neo-tools.service neo-tools@.service; do
      rm -f -- "$UNIT_DIR/$unit.d/$DROPIN"
      rmdir -- "$UNIT_DIR/$unit.d" 2>/dev/null || true
    done
    rm -f -- "$MARKER"
    systemctl daemon-reload
    echo "agent folders under /home removed; no file was deleted. Restart the tool daemons to apply."
    ;;
  *)
    die "usage: neo-agent-homes enable USER | add NAME | remove NAME | disable | status"
    ;;
esac
