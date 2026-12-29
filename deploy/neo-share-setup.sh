#!/usr/bin/env bash
# neo-share-setup
# Sets up the share folder of one person, `~/neo-share`: what they put there they can lend to an agent,
# from the web interface (Settings, Sharing) or with `neo-share grant`, without root. Run ONCE as root:
#
#   neo-share-setup enable USER   group `neo-share` (the agents' accounts), the folder, the daemons' view of it
#                                 (/srv/neo-share), the root `share`, the service that writes the rights as USER,
#                                 and `tools.share_socket` in config.yaml (idempotent)
#   neo-share-setup disable       back: the folder and the files in it stay where they are
#   neo-share-setup status        whose folder is shared (empty: none)
#
# The caller restarts neo-tools and neo after a change. `NEO_SHARE_ROOT` prefixes /etc, /srv and /var, with
# NEO_AS, AS_USER, GROUPADD, USERMOD, GETENT and SYSTEMCTL: for the tests only.
set -euo pipefail

R=${NEO_SHARE_ROOT:-}
UNIT_DIR=$R/etc/systemd/system
MARKER=$R/etc/neo/share-folder
ROOTS_FILE=$R/etc/neo/tools-roots
CONFIG=$R/var/lib/neo/config.yaml
MOUNT=/srv/neo-share
SOCKET=/run/neo-share/share.sock
GROUP=neo-share
MARK='# neo-share-setup'
DROPIN=share-folder.conf
ROOT_LINE="share:rw:$MOUNT"
UNITS="neo-share.socket neo-share@.service neo-share-lock.service neo-share-lock.path"
GROUPADD=${GROUPADD:-groupadd}
USERMOD=${USERMOD:-usermod}
GETENT=${GETENT:-getent}
SYSTEMCTL=${SYSTEMCTL:-systemctl}
read -r -a AS <<<"${NEO_AS-runuser -u neo --}"
# The person's folder is only touched under their own account: root follows no path of theirs.
read -r -a AS_USER <<<"${AS_USER-runuser -u}"

die() { echo "neo-share-setup: $*" >&2; exit 1; }
need_root() { [[ -n $R || $EUID -eq 0 ]] || die "run as root (sudo)"; }
reader() { [[ -f $MARKER ]] && head -n 1 "$MARKER" || true; }
as_person() { # USER COMMAND...
  local u=$1
  shift
  if [[ ${#AS_USER[@]} -gt 0 ]]; then "${AS_USER[@]}" "$u" -G "$GROUP" -- "$@"; else "$@"; fi
}

# Adds or removes `share_socket` under `tools:` of config.yaml, by the server's own account.
config_line() { # add|remove
  [[ -f $CONFIG && ! -L $CONFIG ]] || die "$CONFIG is not there: install neo first"
  if [[ $1 == add ]]; then
    "${AS[@]}" grep -qE '^[[:space:]]+share_socket:' "$CONFIG" && return 0
    ! "${AS[@]}" grep -qE '^tools:[[:space:]]*[^[:space:]#]' "$CONFIG" \
      || die "config.yaml writes 'tools:' on one line: add 'share_socket: $SOCKET' to it by hand"
    "${AS[@]}" bash -c '
      set -euo pipefail
      cfg=$1
      cp -p -- "$cfg" "$cfg.bak-share"
      tmp=$(mktemp "$cfg.XXXXXX")
      awk -v sock="$2" '\''
        function add(pad) { print pad "share_socket: " sock; done = 1 }
        held && !done && !/^[[:space:]]*(#.*)?$/ {
          match($0, /^ */); add(RLENGTH > 0 ? substr($0, 1, RLENGTH) : "  "); held = 0
        }
        { print }
        /^tools:[[:space:]]*(#.*)?$/ { held = 1 }
        END { if (!done) { if (!held) print "tools:"; add("  ") } }
      '\'' "$cfg" >"$tmp"
      chmod --reference="$cfg" "$tmp"
      mv -f -- "$tmp" "$cfg"
    ' _ "$CONFIG" "$SOCKET"
  else
    "${AS[@]}" sed -i -E '/^[[:space:]]+share_socket:/d' "$CONFIG"
  fi
}

write_units() { # USER HOME
  local dir=$2/neo-share
  cat >"$UNIT_DIR/neo-share.socket" <<EOF
$MARK
[Unit]
Description=neo share folder service socket

[Socket]
ListenStream=$SOCKET
SocketUser=neo
SocketGroup=neo
SocketMode=0600
DirectoryMode=0755
Accept=yes
MaxConnections=4
RemoveOnStop=yes

[Install]
WantedBy=sockets.target
EOF
  # One request, as the person, seeing nothing of /home but the share folder.
  cat >"$UNIT_DIR/neo-share@.service" <<EOF
$MARK
[Unit]
Description=neo share folder service (one request)

[Service]
Type=simple
ExecStart=/usr/local/bin/neo-share --root $dir serve --allow-user neo
StandardInput=socket
StandardOutput=socket
StandardError=journal
User=$1
RuntimeMaxSec=180
UMask=0077
NoNewPrivileges=yes
CapabilityBoundingSet=
ProtectSystem=strict
ProtectHome=tmpfs
BindPaths=$dir
PrivateTmp=yes
PrivateDevices=yes
PrivateNetwork=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_UNIX
RestrictNamespaces=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
EOF
  # A folder moved in keeps its mode: it is closed as soon as it arrives.
  cat >"$UNIT_DIR/neo-share-lock.service" <<EOF
$MARK
[Unit]
Description=neo: close what arrives in the share folder

[Service]
Type=oneshot
ExecStart=/usr/local/bin/neo-share --root $dir lock
User=$1
NoNewPrivileges=yes
CapabilityBoundingSet=
ProtectSystem=strict
ProtectHome=tmpfs
BindPaths=$dir
EOF
  cat >"$UNIT_DIR/neo-share-lock.path" <<EOF
$MARK
[Unit]
Description=neo: watch the share folder

[Path]
PathChanged=$dir

[Install]
WantedBy=multi-user.target
EOF
}

enable() { # USER
  local user=$1 entry home unit old u
  [[ $user =~ ^[a-z_][a-z0-9_-]{0,31}$ && $user != root && $user != neo && $user != neo-* ]] \
    || die "'$user' must be the account of a person"
  entry=$("$GETENT" passwd "$user") || die "no account '$user'"
  home=$(cut -d: -f6 <<<"$entry")
  [[ $home =~ ^/[A-Za-z0-9._/-]+$ && $home != / ]] || die "the home folder of $user cannot be used: $home"
  old=$(reader)
  [[ -z $old || $old == "$user" ]] || die "the share folder of $old is set up: run 'disable' first"
  if [[ -f $ROOTS_FILE ]] && grep -q '^share:' "$ROOTS_FILE" && ! grep -qxF "$ROOT_LINE" "$ROOTS_FILE"; then
    die "$ROOTS_FILE already has another root named 'share'"
  fi

  "$GETENT" group "$GROUP" >/dev/null || "$GROUPADD" --system "$GROUP"
  # The agents' accounts read the folder through the group; new ones join when they are created.
  for u in neo-tools $("$GETENT" passwd | cut -d: -f1 | grep '^neo-p-' || true); do
    "$USERMOD" -a -G "$GROUP" "$u"
  done

  as_person "$user" bash -c '
    set -eu
    d=$1
    [ ! -L "$d" ] || { echo "neo-share-setup: $d is a symbolic link: refusing" >&2; exit 1; }
    mkdir -p "$d"
    chgrp "$2" "$d"
    chmod 0750 "$d"
  ' _ "$home/neo-share" "$GROUP"

  install -d -m 0755 "$R$MOUNT" "$R/etc/neo"
  for unit in neo-tools.service neo-tools@.service; do
    install -d -m 0755 "$UNIT_DIR/$unit.d"
    printf '%s\n[Service]\nBindPaths=-%s/neo-share:%s\n' "$MARK" "$home" "$MOUNT" >"$UNIT_DIR/$unit.d/$DROPIN"
    chmod 0644 "$UNIT_DIR/$unit.d/$DROPIN"
  done
  grep -qxF "$ROOT_LINE" "$ROOTS_FILE" 2>/dev/null || printf '%s\n' "$ROOT_LINE" >>"$ROOTS_FILE"
  chmod 0644 "$ROOTS_FILE"
  write_units "$user" "$home"
  printf '%s\n' "$user" >"$MARKER"
  config_line add
  $SYSTEMCTL daemon-reload
  $SYSTEMCTL enable --now neo-share.socket neo-share-lock.path
  echo "neo-share-setup: $home/neo-share is ready; lend its folders in Settings, Sharing"
}

disable() {
  [[ -n $(reader) ]] || return 0
  $SYSTEMCTL disable --now neo-share.socket neo-share-lock.path || true
  local u
  for u in $UNITS; do rm -f -- "$UNIT_DIR/$u"; done
  for u in neo-tools.service neo-tools@.service; do rm -f -- "$UNIT_DIR/$u.d/$DROPIN"; done
  [[ ! -f $ROOTS_FILE ]] || sed -i "\\|^$ROOT_LINE\$|d" "$ROOTS_FILE"
  [[ ! -f $CONFIG ]] || config_line remove
  rm -f -- "$MARKER"
  $SYSTEMCTL daemon-reload
  echo "neo-share-setup: off; the files stay where they are"
}

case ${1:-} in
  enable) need_root; [[ $# -eq 2 ]] || die "usage: neo-share-setup enable USER"; enable "$2" ;;
  disable) need_root; disable ;;
  status) reader ;;
  *) die "usage: neo-share-setup enable USER | disable | status" ;;
esac
