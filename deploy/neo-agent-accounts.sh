#!/usr/bin/env bash
# neo-agent-accounts
# Gives each agent its own Linux account and tool daemon on an installation that had a single one:
# creates the accounts, moves each agent's folders from the shared daemon to its own, and tells the
# server where the sockets are (`tools.profile_socket`, `tools.provisioner_socket` of config.yaml).
#
#   neo db agent-folders | neo-agent-accounts apply     (neo.service and neo-tools STOPPED)
#
# Exit 0: done, or already done. Exit 3: not possible here, NOTHING was changed (the single daemon stays).
# Root only. Nothing is deleted. A failure puts the moved folders back.
# `NEO_ACCOUNTS_ROOT` prefixes /etc and /var, with NEO_AS, PROVISION and CHOWN: for the tests only.
set -euo pipefail

R=${NEO_ACCOUNTS_ROOT:-}
BASE=$R/var/lib/neo-tools
CONFIG=$R/var/lib/neo/config.yaml
PROVISION=${PROVISION:-/usr/local/bin/neo-provision-profile}
CHOWN=${CHOWN:-chown}
# config.yaml belongs to the server's account: it is that account which rewrites it.
read -r -a AS <<<"${NEO_AS-runuser -u neo --}"
SOCKET_TEMPLATE='/run/neo-tools/{profile}.sock'
PROVISIONER_SOCK=/run/neo-provisioner/provision.sock

stay() { echo "neo-agent-accounts: $*; the single tool daemon stays" >&2; exit 3; }
die() { echo "neo-agent-accounts: $*" >&2; exit 1; }

valid_name() { [[ "$1" =~ ^[a-z0-9][a-z0-9_-]{0,19}$ && "$1" != default ]]; }
valid_key() { [[ "$1" =~ ^(p|s|c|e)_[A-Za-z0-9_-]{1,80}$ ]]; }

[[ ${1:-} == apply ]] || die "usage: neo db agent-folders | neo-agent-accounts apply"
[[ -n $R || $EUID -eq 0 ]] || die "run as root (sudo)"

agents=() folders=()
while read -r kind name key; do
    case $kind in
        agent)
            valid_name "$name" || stay "the agent '$name' cannot have an account (a-z 0-9 _ -, at most 20 characters)"
            agents+=("$name")
            ;;
        folder)
            valid_name "$name" && valid_key "$key" || die "unexpected line: folder $name $key"
            folders+=("$name $key")
            ;;
        '') ;;
        *) die "unexpected line: $kind $name $key" ;;
    esac
done

[[ -f $CONFIG && ! -L $CONFIG ]] || stay "$CONFIG is not there"
# The server writes `profile_socket: null` in a new config.yaml: only a path counts.
if "${AS[@]}" grep -qE "^[[:space:]]+profile_socket:[[:space:]]*[\"']?/" "$CONFIG"; then
    echo "neo-agent-accounts: each agent already has its own tool daemon"
    exit 0
fi
# `tools:` written on one line (`tools: {…}`) is left to a person.
if "${AS[@]}" grep -qE '^tools:[[:space:]]*[^[:space:]#]' "$CONFIG"; then
    stay "config.yaml writes 'tools:' on one line"
fi

done_moves=()
undo() {
    local m
    for m in "${done_moves[@]}"; do
        mv -- "${m#*|}" "${m%%|*}" || echo "neo-agent-accounts: put back ${m#*|} to ${m%%|*} by hand" >&2
        "$CHOWN" -R -h neo-tools:neo-tools "${m%%|*}" || true
    done
}
trap 'rc=$?; [[ $rc -eq 0 ]] || undo' EXIT

for name in "${agents[@]}"; do
    "$PROVISION" "$name" || die "no account for the agent $name"
done

for entry in "${folders[@]}"; do
    name=${entry%% *} key=${entry#* }
    src=$BASE/workspaces/$key dst=$BASE/profiles/$name/$key
    [[ -d $src && ! -L $src ]] || continue
    if [[ -e $dst ]]; then
        echo "neo-agent-accounts: $dst already exists, $src is left where it is" >&2
        continue
    fi
    # A file hard-linked elsewhere (another agent's folder, a key of the shared daemon) must not change
    # owner with this one: it gets a copy of its own.
    while IFS= read -r -d '' f; do
        copy=$(mktemp "${f%/*}/.neo-copy.XXXXXX")
        cp --preserve=mode,timestamps -- "$f" "$copy"
        mv -f -- "$copy" "$f"
    done < <(find "$src" -xdev -type f -links +1 -print0)
    mv -- "$src" "$dst"
    done_moves+=("$src|$dst")
    "$CHOWN" -R -h "neo-p-$name:neo-p-$name" "$dst"
    echo "neo-agent-accounts: $key now belongs to the agent $name"
done

# The two lines of config.yaml, added (or put in place of the empty ones) without reformatting anything,
# with a copy of the file kept.
"${AS[@]}" bash -c '
    set -euo pipefail
    cfg=$1
    cp -p -- "$cfg" "$cfg.bak-accounts"
    tmp=$(mktemp "$cfg.XXXXXX")
    awk -v sock="$2" -v prov="$3" '\''
        function add(pad) { print pad "profile_socket: " sock; print pad "provisioner_socket: " prov; done = 1 }
        /^[[:space:]]+(profile_socket|provisioner_socket):/ { next }
        held && !done && !/^[[:space:]]*(#.*)?$/ {
            match($0, /^ */); add(RLENGTH > 0 ? substr($0, 1, RLENGTH) : "  "); held = 0
        }
        { print }
        /^tools:[[:space:]]*(#.*)?$/ { held = 1 }
        END { if (!done) { if (!held) print "tools:"; add("  ") } }
    '\'' "$cfg" >"$tmp"
    chmod --reference="$cfg" "$tmp"
    mv -f -- "$tmp" "$cfg"
' _ "$CONFIG" "$SOCKET_TEMPLATE" "$PROVISIONER_SOCK"

echo "neo-agent-accounts: ${#agents[@]} agent(s) with their own account; new ones get theirs on their first use of a tool"
if [[ -s $R/etc/neo/tools-roots && ${#agents[@]} -gt 0 ]]; then
    echo "neo-agent-accounts: folders of the host (--tools-root) are open to neo-tools only; to open one to an agent:"
    echo "    sudo setfacl -R -m u:neo-p-NAME:rwX PATH && sudo setfacl -R -d -m u:neo-p-NAME:rwX PATH"
fi
