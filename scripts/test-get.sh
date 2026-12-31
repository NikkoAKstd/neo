#!/usr/bin/env bash
# Test de deploy/get.sh SANS réseau : un faux « GitHub » (python3 -m http.server) sert une release et ses actifs ;
# install.sh de l'archive est un faux qui journalise ses arguments. Vérifie : --check, installation, mise à jour,
# archive corrompue refusée, somme de contrôle absente refusée, --download-only.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
GET=$ROOT/deploy/get.sh
T=$(mktemp -d)
PORT=$((20000 + RANDOM % 20000))
SRV=
trap '[ -n "$SRV" ] && kill "$SRV" 2>/dev/null; rm -rf "$T"' EXIT
PASS=0 FAIL=0
pass() { PASS=$((PASS + 1)); printf 'ok   %s\n' "$*"; }
fail() { FAIL=$((FAIL + 1)); printf 'FAIL %s\n' "$*"; }

[ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || { echo "test-get.sh : Linux x86_64 seulement (archive factice x86_64-linux)"; exit 0; }
command -v python3 >/dev/null || { echo "python3 requis"; exit 0; }

mk_release() { # $1 = version
    local v=$1 n=neo-$1-x86_64-linux
    mkdir -p "$T/pkg/bin" "$T/www/repos/o/r/releases/assets"
    printf '#!/bin/sh\necho "install.sh $*" >> "%s/install.log"\nexit %s\n' "$T" "${FAKE_RC:-0}" >"$T/pkg/install.sh"
    chmod 0755 "$T/pkg/install.sh"
    echo "$v" >"$T/pkg/VERSION"
    printf '%s\n' "${FAKE_NEO:-bin}" >"$T/pkg/bin/neo"
    (cd "$T/pkg" && sha256sum install.sh VERSION bin/* >SHA256SUMS && tar czf "$T/www/repos/o/r/releases/assets/1" *)
    (cd "$T/www/repos/o/r/releases/assets" && cp 1 "$n.tar.gz" && sha256sum "$n.tar.gz" >2.txt && sed "s/ .*/  $n.tar.gz/" 2.txt >2 && rm 2.txt "$n.tar.gz")
    cat >"$T/www/repos/o/r/releases/latest" <<J
{
  "tag_name": "$v",
  "assets": [
    {
      "url": "http://127.0.0.1:$PORT/repos/o/r/releases/assets/1",
      "id": 1,
      "name": "$n.tar.gz"
    },
    {
      "url": "http://127.0.0.1:$PORT/repos/o/r/releases/assets/2",
      "id": 2,
      "name": "$n.tar.gz.sha256"
    }
  ]
}
J
    cp "$T/www/repos/o/r/releases/latest" "$T/www/repos/o/r/releases/tags_$v" 2>/dev/null
}
# Les sommes décrivent le nom de l'archive : on la sert sous ce nom dans le répertoire courant du contrôle.
mk_release v1.2.0
# Comme GitHub : un jeton invalide est refusé (401), même pour un dépôt public.
cat >"$T/serve.py" <<'P'
import functools, http.server, sys
class H(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.headers.get("Authorization") == "Bearer expire":
            return self.send_error(401)
        if "/limite/" in self.path:
            return self.send_error(403)
        super().do_GET()
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), functools.partial(H, directory=sys.argv[2])).serve_forever()
P
python3 -I "$T/serve.py" "$PORT" "$T/www" >/dev/null 2>&1 &
SRV=$!
sleep 1
run() { NEO_API=http://127.0.0.1:$PORT NEO_REPO=o/r HOME="$T/home" PATH="$T/nobin:$PATH" "$GET" "$@" 2>&1; }
mkdir -p "$T/home" "$T/nobin"
# Faux sudo : le même test vaut pour root et pour un compte ordinaire, sans jamais devenir root.
printf '#!/bin/sh\n[ "$1" != -n ] || shift\nexec "$@"\n' >"$T/nobin/sudo"; chmod +x "$T/nobin/sudo"

out=$(NEO_CURRENT_VERSION=1.1.0 run --check); echo "$out" | grep -q "1.1.0 -> 1.2.0" && pass "--check annonce la mise à jour" || fail "--check : $out"
out=$(NEO_API=http://127.0.0.1:$PORT NEO_REPO=o/limite HOME="$T/home" PATH="$T/nobin:$PATH" "$GET" --check 2>&1); echo "$out" | grep -q "60 par heure" && pass "limite de GitHub : dite" || fail "limite de GitHub : $out"
out=$(NEO_API=http://127.0.0.1:$PORT NEO_REPO=o/absent HOME="$T/home" PATH="$T/nobin:$PATH" "$GET" --check 2>&1); echo "$out" | grep -q "release introuvable" && pass "release absente : dite" || fail "release absente : $out"
out=$(NEO_CURRENT_VERSION=1.2.0 run --check); echo "$out" | grep -q "À jour" && pass "--check : à jour" || fail "--check à jour : $out"
out=$(NEO_CURRENT_VERSION=1.2.0 run); echo "$out" | grep -q "Déjà à jour" && pass "rien à faire si à jour" || fail "déjà à jour : $out"
out=$(NEO_CURRENT_VERSION=1.3.0-rc.2 run --check); echo "$out" | grep -q "À jour : 1.3.0-rc.2" && pass "préversion plus récente : pas de retour en arrière" || fail "préversion --check : $out"
out=$(NEO_CURRENT_VERSION=1.10.0-rc.1 run); echo "$out" | grep -q "Déjà à jour" && pass "préversion 1.10 après 1.2 : rien à faire" || fail "préversion : $out"
out=$(NEO_CURRENT_VERSION=1.2.0-dev+4c56139 run --check); echo "$out" | grep -q "À jour : 1.2.0-dev+4c56139" && pass "développement parti de la dernière stable : à jour" || fail "dev --check : $out"
out=$(NEO_CURRENT_VERSION=1.1.0-dev+4c56139 run --check); echo "$out" | grep -q "1.1.0-dev+4c56139 -> 1.2.0" && pass "développement plus ancien : la version stable est proposée" || fail "dev vers stable : $out"
out=$(NEO_CURRENT_VERSION=1.2.0-rc.4 run --check); echo "$out" | grep -q "1.2.0-rc.4 -> 1.2.0" && pass "préversion : la version stable est proposée" || fail "rc vers stable : $out"

rm -f "$T/install.log"
out=$(run -- --tailscale-login me@example.org); rc=$?
if [ $rc -eq 0 ] && ! echo "$out" | grep -q "awk: warning" && grep -q "install.sh --tailscale-login me@example.org" "$T/install.log"; then pass "première installation : install.sh reçoit les arguments"; else fail "installation ($rc) : $out"; fi

rm -f "$T/install.log"
out=$(GH_TOKEN=expire run --force -- --tools-namespaces allow); rc=$?
if [ $rc -eq 0 ] && echo "$out" | grep -q "Jeton GitHub refusé" && grep -q "tools-namespaces allow" "$T/install.log"; then pass "jeton expiré : ignoré pour un dépôt public"; else fail "jeton expiré ($rc) : $out"; fi

# `curl … | bash` dans un vrai terminal : l'installation doit se lancer sans rien attendre au clavier.
rm -f "$T/install.log"
cat >"$T/pty.py" <<'P'
import os, pty, select, signal, sys, time
pid, fd = pty.fork()
if pid == 0:
    os.execvp("bash", ["bash", "-c", sys.argv[1]])
end = time.time() + 15
while time.time() < end:
    if select.select([fd], [], [], 1)[0]:
        try:
            d = os.read(fd, 4096)
        except OSError:
            break
        if not d:
            break
        sys.stdout.write(d.decode(errors="replace"))
else:
    os.kill(pid, signal.SIGKILL)
    print("BLOQUÉ")
P
out=$(NEO_API=http://127.0.0.1:$PORT NEO_REPO=o/r HOME="$T/home" PATH="$T/nobin:$PATH" python3 -I "$T/pty.py" "cat '$GET' | bash -s -- --force -- --tools-namespaces allow")
if ! echo "$out" | grep -q BLOQUÉ && grep -q "tools-namespaces allow" "$T/install.log" 2>/dev/null; then pass "curl | bash dans un terminal : installe sans attendre"; else fail "curl | bash dans un terminal : $out"; fi

out=$(NEO_CURRENT_VERSION=1.1.0 run --download-only --dir "$T/dl"); [ -f "$T/dl/VERSION" ] && [ ! -s "$T/install.log.2" ] && pass "--download-only décompresse sans installer" || fail "download-only : $out"

# Image Docker ou sandbox : le fichier repère refuse l'installation, --check dit comment faire, même sans archive (arm64).
for kind in docker docker-compose docker-sandbox homebrew; do
    echo $kind >"$T/kind"
    rm -f "$T/install.log"
    out=$(NEO_INSTALL_KIND_FILE="$T/kind" NEO_CURRENT_VERSION=1.1.0 run); rc=$?
    [ $rc -ne 0 ] && echo "$out" | grep -q "pas de mise à jour ici" && [ ! -e "$T/install.log" ] && pass "$kind : rien n'est installé" || fail "$kind ($rc) : $out"
done
printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo riscv64 ;; esac\n' >"$T/nobin/uname"; chmod +x "$T/nobin/uname"
echo docker-sandbox >"$T/kind"
out=$(NEO_INSTALL_KIND_FILE="$T/kind" NEO_CURRENT_VERSION=1.1.0 run --check); echo "$out" | grep -q "recréez le sandbox" && pass "--check dit comment mettre à jour, sur toute plateforme" || fail "--check sandbox : $out"
rm "$T/nobin/uname"

# Linux arm64 (uname simulé) : son archive est prise, pas celle de x86_64.
printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo aarch64 ;; esac\n' >"$T/nobin/uname"; chmod +x "$T/nobin/uname"
out=$(run --download-only --dir "$T/dl-arm"); echo "$out" | grep -q "n'a pas d'archive aarch64-linux" && pass "arm64 : l'archive x86_64 n'est pas prise" || fail "arm64 sans archive : $out"
sed -i s/x86_64-linux/aarch64-linux/ "$T/www/repos/o/r/releases/latest" "$T/www/repos/o/r/releases/assets/2"
out=$(run --download-only --dir "$T/dl-arm"); rc=$?
[ $rc -eq 0 ] && echo "$out" | grep -q "aarch64-linux" && pass "arm64 : archive aarch64-linux installée" || fail "arm64 ($rc) : $out"
rm "$T/nobin/uname"; mk_release v1.2.0

# Une installation Hermes-rust, l'ancien nom : version lue par son enveloppeur ; un AUTRE programme `neo` est ignoré.
mkdir -p "$T/home/.local/bin"
printf '#!/bin/sh\necho "hermes 0.61.0"\n' >"$T/home/.local/bin/hermes"; chmod +x "$T/home/.local/bin/hermes"
printf '#!/bin/sh\ntouch "%s/pluie"\n' "$T" >"$T/nobin/neo"; chmod +x "$T/nobin/neo"
out=$(run --check); echo "$out" | grep -q "0.61.0 -> 1.2.0" && pass "installation Hermes-rust reconnue" || fail "ancienne installation : $out"
[ ! -e "$T/pluie" ] && pass "un autre programme nommé neo n'est jamais lancé" || fail "un autre programme neo a été lancé"

# Dépôt pas encore renommé : repli sur l'ancien nom.
mkdir -p "$T/www/repos/NikkoAKstd"; ln -s ../o/r "$T/www/repos/NikkoAKstd/hermes-rust"
out=$(NEO_API=http://127.0.0.1:$PORT NEO_CURRENT_VERSION=1.1.0 HOME="$T/home" "$GET" --check 2>&1)
echo "$out" | grep -q "1.1.0 -> 1.2.0" && pass "repli sur l'ancien nom du dépôt" || fail "repli : $out"

# Poste Linux : la CLI dans le compte, sans install.sh ni sudo ; les outils isolés seulement s'ils sont demandés.
H=$T/poste; mkdir -p "$H" "$T/units"
FAKE_NEO='#!/bin/sh
[ "$1" = version ] && echo "neo 1.2.0" || echo "neo $*" >>"'$T'/neo.log"'
mk_release v1.2.0
cli() { env -u SUDO_USER HOME="$H" NEO_UNIT_DIR="$T/units" NEO_API=http://127.0.0.1:$PORT NEO_REPO=o/r PATH="$T/nobin:$PATH" setsid -w "$GET" "$@" 2>&1; }
if [ -x /usr/local/bin/neo-server ] || [ -x /usr/local/bin/hermes-server ]; then echo "neo est installé ici : tests de --cli sautés"; else
rm -f "$T/install.log" "$T/neo.log"
out=$(cli --cli); rc=$?
[ $rc -eq 0 ] && [ -x "$H/.local/bin/neo" ] && [ ! -e "$T/install.log" ] && [ ! -e "$T/neo.log" ] && echo "$out" | grep -q -- "--cli --tools" && echo "$out" | grep -q "neo setup" &&
    pass "--cli : la CLI seule, et comment ajouter les outils" || fail "--cli ($rc) : $out"
out=$(cli --cli --tools -- --tools-root p:rw:/srv/p); rc=$?
[ $rc -eq 0 ] && grep -qx "install.sh tools --for-user $(id -un) --tools-root p:rw:/srv/p" "$T/install.log" && grep -qx "neo config set tools.enabled true" "$T/neo.log" &&
    pass "--cli --tools : démon installé pour ce compte, même si la CLI est à jour, puis activé" || fail "--cli --tools ($rc) : $out"
rm -f "$T/install.log" "$T/neo.log"
out=$(NEO_CURRENT_VERSION=1.1.0 cli); rc=$?
[ $rc -eq 0 ] && [ ! -e "$T/install.log" ] && ! echo "$out" | grep -q "Outils isolés" && pass "neo update sur un poste : la CLI seule, jamais le service" || fail "mise à jour d'un poste ($rc) : $out"
mkdir -p "$T/units/neo-tools.socket.d"; touch "$T/units/neo-tools.socket.d/person.conf"
out=$(NEO_CURRENT_VERSION=1.1.0 cli); rc=$?
[ $rc -eq 0 ] && grep -q "install.sh tools --for-user" "$T/install.log" && pass "neo update : le démon du poste suit la CLI" || fail "mise à jour du démon ($rc) : $out"
if [ "$(id -u)" -ne 0 ]; then
    cp "$T/nobin/sudo" "$T/sudo.ok"; printf '#!/bin/sh\nexit 1\n' >"$T/nobin/sudo"; rm -f "$T/install.log"
    out=$(NEO_CURRENT_VERSION=1.1.0 cli); rc=$?
    [ $rc -eq 0 ] && [ ! -e "$T/install.log" ] && echo "$out" | grep -q "laissé tel quel" && pass "mise à jour sans clavier : le démon attend, la CLI est à jour" || fail "mise à jour sans clavier ($rc) : $out"
    cp "$T/sudo.ok" "$T/nobin/sudo"
fi
rm -f "$T/install.log" "$T/neo.log"; FAKE_RC=3 mk_release v1.2.0
out=$(cli --cli --tools); rc=$?
[ $rc -ne 0 ] && [ ! -e "$T/neo.log" ] && echo "$out" | grep -q "n'ont pas pu" && pass "démon en échec : dit, et tools.enabled n'est pas touché" || fail "démon en échec ($rc) : $out"
rm -r "$T/units/neo-tools.socket.d"; touch "$T/units/neo.service"; rm -f "$T/install.log"
out=$(cli --cli --tools); rc=$?
[ $rc -ne 0 ] && echo "$out" | grep -q "déjà son démon" && pass "service complet présent : --tools refusé" || fail "service présent ($rc) : $out"
rm "$T/units/neo.service"
out=$(cli --tools); rc=$?
[ $rc -ne 0 ] && echo "$out" | grep -q "vont avec --cli" && pass "--tools sans --cli : refusé" || fail "--tools seul ($rc) : $out"
fi
FAKE_NEO=; mk_release v1.2.0

# macOS (uname simulé) : les anciennes commandes deviennent des liens, `neo` apparaît même à version égale.
printf '#!/bin/sh\ncase "$1" in -s) echo Darwin ;; -m) echo arm64 ;; esac\n' >"$T/nobin/uname"; chmod +x "$T/nobin/uname"
echo bin >"$T/pkg/bin/neo-server"; mkdir -p "$T/pkg/web"; echo page >"$T/pkg/web/index.html"
mk_release v1.2.0; sed -i s/x86_64-linux/aarch64-macos/ "$T/www/repos/o/r/releases/latest" "$T/www/repos/o/r/releases/assets/2"
L=$T/home/.local; echo old >"$L/bin/hermes-server"; mkdir -p "$L/share/hermes-rust/web"
out=$(NEO_CURRENT_VERSION=1.2.0 run)
if [ "$(readlink "$L/bin/hermes")" = neo ] && [ "$(readlink "$L/bin/hermes-server")" = neo-server ] && [ -f "$L/bin/neo" ] && [ "$(cat "$L/share/hermes-rust/web/index.html")" = page ]; then pass "macOS : hermes devient un lien vers neo"; else fail "macOS : $out"; fi
rm "$T/nobin/uname" "$T/nobin/neo"; rm -r "$T/pkg/web" "$T/pkg/bin/neo-server"; mk_release v1.2.0

# Archive corrompue : la somme ne correspond plus.
printf 'x' >>"$T/www/repos/o/r/releases/assets/1"
out=$(run --force); rc=$?
[ $rc -ne 0 ] && echo "$out" | grep -q "invalide" && pass "archive corrompue refusée" || fail "corrompue ($rc) : $out"

# Release sans somme de contrôle.
mk_release v1.2.0
sed -i '/"name": ".*sha256"/,+1d' "$T/www/repos/o/r/releases/latest" 2>/dev/null
python3 - "$T/www/repos/o/r/releases/latest" <<'P'
import json,re,sys
p=sys.argv[1]; s=open(p).read()
s=re.sub(r',\s*\{[^{}]*sha256[^{}]*\}','',s) if '"name": "neo-v1.2.0-x86_64-linux.tar.gz.sha256"' in s else s
open(p,'w').write(s)
P
out=$(run --force); rc=$?
[ $rc -ne 0 ] && echo "$out" | grep -q "somme de contrôle" && pass "release sans somme refusée" || fail "sans somme ($rc) : $out"

printf '\n%d ok, %d échec(s)\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
