#!/usr/bin/env bash
# Test du chart Helm (deploy/helm/neo) sans cluster : lint, rendu des variantes et composants, refus des réglages incomplets.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
CHART=$ROOT/deploy/helm/neo
command -v helm >/dev/null || { echo "test-helm-chart.sh : helm absent, rien de vérifié"; exit 0; }
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
PASS=0 FAIL=0
check() { local name=$1; shift; if "$@" >"$T/out" 2>&1; then PASS=$((PASS + 1)); echo "ok   $name"; else FAIL=$((FAIL + 1)); echo "FAIL $name"; tail -5 "$T/out"; fi; }
not() { ! "$@"; }
render() { helm template neo "$CHART" -n neo "$@"; }

TS=(--set variant=tailscale --set 'allowedLogins={a@example.com}' --set secrets.llm.existingSecret=neo-llm --set secrets.tailscale.existingSecret=neo-tailscale)
IN=(--set variant=ingress --set 'allowedLogins={a@example.com}' --set secrets.llm.existingSecret=neo-llm --set secrets.sso.existingSecret=neo-sso --set ingress.host=neo.example.com)
ALL=(--set tools.enabled=true --set mcp.enabled=true --set engine.enabled=true --set postgresHa.enabled=true)
for v in TS IN; do
    declare -n args=$v
    check "$v : lint" helm lint "$CHART" "${args[@]}"
    check "$v : rendu" render "${args[@]}"
    check "$v : tous les composants" render "${args[@]}" "${ALL[@]}"
done
render "${TS[@]}" >"$T/ts.yaml"
render "${IN[@]}" >"$T/in.yaml"
check "tailscale : ni Service ni Ingress" not grep -qE '^kind: (Service|Ingress)$' "$T/ts.yaml"
check "ingress : le Service ne vise qu'oauth2-proxy" grep -q 'targetPort: http' "$T/in.yaml"
check "les volumes survivent à helm uninstall" test "$(grep -c 'helm.sh/resource-policy: keep' "$T/ts.yaml")" = 2
check "sans composant, aucun conteneur privilégié" not grep -q SYS_ADMIN "$T/in.yaml"
render "${IN[@]}" --set tools.enabled=true --set tools.resources.limits.memory=4Gi >"$T/tools.yaml"
check "outils : la mémoire du conteneur se règle" grep -q 'memory: 4Gi' "$T/tools.yaml"
render "${IN[@]}" --set tools.enabled=true --set tools.resources=null >"$T/tools.yaml"
check "outils : jamais sans limite de mémoire" grep -q 'memory: 1Gi' "$T/tools.yaml"
render "${IN[@]}" --set tools.enabled=true --set tools.workspace.size=20Gi --set storage.className=rapide >"$T/work.yaml"
check "espace de travail : sur son volume, à la taille demandée" grep -q 'storage: 20Gi' "$T/work.yaml"
check "espace de travail : monté" grep -q 'claimName: neo-tools-work' "$T/work.yaml"
check "espace de travail : la classe des données par défaut" test "$(grep -c 'storageClassName: "rapide"' "$T/work.yaml")" = 2
check "espace de travail : les deux volumes survivent à helm uninstall" test "$(grep -c 'helm.sh/resource-policy: keep' "$T/work.yaml")" = 2
check "espace de travail : le quota des outils de fichiers suit" grep -q '"21474836480"' "$T/work.yaml"
check "espace de travail : l'agent sait qu'il reste" grep -q 'NEO_WORKSPACE_KEPT' "$T/work.yaml"
render "${IN[@]}" --set tools.enabled=true --set tools.workspace.persistent=false --set tools.workspace.size=3Gi >"$T/work.yaml"
check "espace de travail temporaire : sa taille se règle" grep -q 'emptyDir: { sizeLimit: 3Gi }' "$T/work.yaml"
check "espace de travail temporaire : ni volume ni promesse" not grep -qE 'neo-tools-work|NEO_WORKSPACE_KEPT' "$T/work.yaml"
render "${IN[@]}" --set tools.enabled=true --set tools.workspace.existingClaim=mes-projets >"$T/work.yaml"
check "espace de travail : un volume existant est monté" grep -q 'claimName: mes-projets' "$T/work.yaml"
check "espace de travail : rien n'est créé à côté d'un volume existant" not grep -q 'neo-tools-work' "$T/work.yaml"
check "espace de travail : taille illisible, refus" not render "${IN[@]}" --set tools.enabled=true --set tools.workspace.size=10GB
render "${IN[@]}" --set tools.enabled=true --set postgresHa.enabled=true >"$T/work.yaml"
check "HA : pas de volume partagé supposé pour l'espace de travail" not grep -q 'neo-tools-work' "$T/work.yaml"
render "${IN[@]}" --set tools.enabled=true --set postgresHa.enabled=true --set tools.workspace.className=nfs >"$T/work.yaml"
check "HA : espace de travail partagé quand sa classe est donnée" test "$(grep -c 'ReadWriteMany' "$T/work.yaml")" = 2
# Les outils hors du pod du serveur (tools.mode).
kinds() { grep -c "^kind: $1\$" "$2"; }
server_pod() { awk '/^# Source: neo.templates.deployment.yaml/{p=1;next} /^# Source/{p=0} p' "$1"; } # le déploiement du serveur seul
MODE=("${IN[@]}" --set tools.enabled=true)
render "${MODE[@]}" --set tools.mode=separate >"$T/mode.yaml"
server_pod "$T/mode.yaml" >"$T/server.yaml"
check "separate : le pod du serveur n'a plus de droit particulier" not grep -qE 'SYS_ADMIN|neo-agents|neo-tools-work' "$T/server.yaml"
check "separate : la liaison ouvre la socket habituelle" grep -q '/run/neo/tools.sock=neo-tools:7443' "$T/server.yaml"
check "separate : un pod d'outils, un seul démon" test "$(kinds Deployment "$T/mode.yaml")" = 2
check "separate : la sonde des outils peut voir la socket" grep -q 'supplementalGroups: \[10001\]' "$T/mode.yaml"
check "separate : seul le serveur atteint les outils" grep -q 'policyTypes: \[Ingress, Egress\]' "$T/mode.yaml"
check "separate : aucun droit sur le cluster" not grep -qE '^kind: (Role|ServiceAccount|ValidatingAdmissionPolicy)$' "$T/mode.yaml"
key() { awk -v s="$1" -v k="$2" '/^kind: /{n=""} $1=="name:"&&n==""{n=$2} n==s&&$1==k":"{print $2; exit}' "$T/mode.yaml"; }
if command -v openssl >/dev/null; then
    for s in tools server; do for f in tls.crt ca.crt; do key "neo-link-$s" "$f" | base64 -d >"$T/$s-$f"; done; done
    check "liaison : chaque bout est prouvé à l'autre" bash -c "openssl verify -CAfile '$T/server-ca.crt' '$T/tools-tls.crt' && openssl verify -CAfile '$T/tools-ca.crt' '$T/server-tls.crt'"
    check "liaison : la clé d'un pod d'outils n'ouvre pas un autre pod d'outils" not openssl verify -CAfile "$T/tools-ca.crt" "$T/tools-tls.crt"
fi
render "${MODE[@]}" --set tools.mode=separate --set tools.link.toolsSecret=a --set tools.link.serverSecret=b >"$T/mode.yaml"
check "liaison : vos Secrets, aucun n'est créé" bash -c "grep -q 'secretName: a' '$T/mode.yaml' && grep -q 'secretName: b' '$T/mode.yaml' && ! grep -q 'neo-link-' '$T/mode.yaml'"
check "liaison : un seul des deux Secrets, refus" not render "${MODE[@]}" --set tools.mode=separate --set tools.link.toolsSecret=a
render "${MODE[@]}" --set tools.mode=separate --set tools.network.mode=allowlist --set 'tools.network.allow={api.example.com:443}' >"$T/mode.yaml"
check "separate : les hôtes autorisés restent joignables" grep -q 'policyTypes: \[Ingress\]' "$T/mode.yaml"
render "${MODE[@]}" --set tools.mode=separate --set postgresHa.enabled=true >"$T/mode.yaml"
check "separate et HA : l'espace de travail est gardé, sans volume partagé" bash -c "grep -q 'claimName: neo-tools-work' '$T/mode.yaml' && [ \$(grep -c 'accessModes: .ReadWriteMany' '$T/mode.yaml') = 1 ]"
render "${MODE[@]}" --set tools.mode=profiles --set 'tools.profiles={dev,legal-fr}' >"$T/mode.yaml"
check "profiles : un pod et un volume par profil" bash -c "[ \$(grep -c 'claimName: neo-tools-work' '$T/mode.yaml') = 3 ] && grep -q 'claimName: neo-tools-work-legal-fr' '$T/mode.yaml' && [ \$(grep -c 'resource-policy: keep' '$T/mode.yaml') = 4 ]"
check "profiles : le serveur sait où les trouver" bash -c "grep -q 'profile-dev.sock=neo-tools-dev:7443' '$T/mode.yaml' && grep -q 'NEO_TOOLS_PROFILE_SOCKET' '$T/mode.yaml'"
check "profiles : nom impossible, refus" not render "${MODE[@]}" --set tools.mode=profiles --set 'tools.profiles={Dev_1}'
check "profiles : default a déjà le sien, refus" not render "${MODE[@]}" --set tools.mode=profiles --set 'tools.profiles={default}'
check "profiles : liste vide, refus" not render "${MODE[@]}" --set tools.mode=profiles
check "mode inconnu : refus" not render "${MODE[@]}" --set tools.mode=pods
check "des profils sans leur mode : refus" not render "${MODE[@]}" --set 'tools.profiles={dev}'
render "${MODE[@]}" --set tools.mode=agents --set 'tools.profiles={dev}' --set tools.agents.max=5 --set tools.agents.resources.limits.memory=3Gi >"$T/mode.yaml"
server_pod "$T/mode.yaml" >"$T/server.yaml"
check "agents : un modèle de pod par profil" bash -c "grep -qE '^  default.json: ' '$T/mode.yaml' && grep -qE '^  dev.json: ' '$T/mode.yaml'"
check "agents : la mémoire des sous-agents se règle" grep -q '3Gi' "$T/mode.yaml"
check "agents : sur le nœud de leur volume" grep -q 'podAffinity' "$T/mode.yaml"
check "agents : le compte est écrit, et celui d'avant revient quand on quitte ce mode" bash -c "grep -q 'serviceAccountName: neo-agents' '$T/server.yaml' && grep -q 'serviceAccountName: default' '$T/ts.yaml'"
check "agents : le nombre de pods est borné" grep -q '"5"' "$T/server.yaml"
check "agents : le jeton n'est monté que dans un conteneur" test "$(grep -c 'agents-account, mountPath' "$T/server.yaml")" = 1
check "agents : le cluster refuse tout autre pod" test "$(kinds ValidatingAdmissionPolicy "$T/mode.yaml")" = 1
render "${MODE[@]}" --set tools.mode=agents --set tools.workspace.accessMode=ReadWriteMany --set tools.agents.admissionPolicy=false >"$T/mode.yaml"
check "agents : volume partagé, ils vont sur d'autres nœuds" not grep -q 'podAffinity' "$T/mode.yaml"
check "agents : sans la politique si on la refuse" not grep -q 'ValidatingAdmissionPolicy' "$T/mode.yaml"
check "agents : sans volume qui reste, refus" not render "${MODE[@]}" --set tools.mode=agents --set tools.workspace.persistent=false
render "${IN[@]}" >"$T/work.yaml"
check "sans outils, pas de volume de travail" not grep -q 'neo-tools-work' "$T/work.yaml"
render "${IN[@]}" --set postgresHa.enabled=true >"$T/ha.yaml"
check "HA : la mise à jour n'attend pas un second pod prêt" grep -q 'maxUnavailable: 1' "$T/ha.yaml"
check "HA : rien n'empêche de vider le nœud du pod actif" not grep -q 'kind: PodDisruptionBudget' "$T/ha.yaml"
render "${IN[@]}" --set storage.existingClaim=mes-donnees >"$T/claim.yaml"
check "volume existant : monté" grep -q 'claimName: mes-donnees' "$T/claim.yaml"
check "volume existant : neo-data n'est pas créé" not grep -q 'name: neo-data' "$T/claim.yaml"
check "variante absente : refus" not render
check "personne d'autorisé : refus" not render "${TS[@]}" --set 'allowedLogins=null'
check "sans clé de modèle : refus" not render "${TS[@]}" --set secrets.llm.existingSecret=
check "ingress sans hôte : refus" not render "${IN[@]}" --set ingress.host=
# Le second Ingress, le seul ouvert à Internet (publicIngress).
PUB=("${IN[@]}" --set publicIngress.enabled=true --set publicIngress.host=bot.example.com)
render "${IN[@]}" --set publicIngress.enabled=false >"$T/off.yaml"
check "public éteint : le rendu ne change pas" cmp -s "$T/in.yaml" "$T/off.yaml"
public() { awk '/^  name: neo-public$/{p=1} /^---/{p=0} p' "$1"; }
paths() { public "$1" | awk '$1=="-"&&$2=="path:"{print $3}' | tr '\n' ' '; }
render "${PUB[@]}" >"$T/pub.yaml"
check "public : deux Ingress" test "$(grep -c '^kind: Ingress' "$T/pub.yaml")" = 2
check "public : seule l'adresse de Teams" test "$(paths "$T/pub.yaml")" = "/api/chat/teams "
check "public : chemin exact" test "$(public "$T/pub.yaml" | grep -c 'pathType: Exact')" = 1
check "public : le SSO laisse passer cet appel" grep -qF 'OAUTH2_PROXY_SKIP_AUTH_ROUTES: "POST=^/api/chat/teams$"' "$T/pub.yaml"
render "${PUB[@]}" --set publicIngress.hooks=true --set 'sso.env.OAUTH2_PROXY_SKIP_AUTH_ROUTES=^/scim/' >"$T/pub.yaml"
check "public : les webhooks si demandés" test "$(paths "$T/pub.yaml")" = "/api/chat/teams /api/hooks/ "
check "public : les routes déjà ouvertes restent" grep -qF 'OAUTH2_PROXY_SKIP_AUTH_ROUTES: "^/scim/,POST=^/api/chat/teams$,POST=^/api/hooks/"' "$T/pub.yaml"
check "public sans nom : refus" not render "${IN[@]}" --set publicIngress.enabled=true
check "public au même nom que l'interface : refus" not render "${IN[@]}" --set publicIngress.enabled=true --set publicIngress.host=neo.example.com
check "public avec Tailscale : refus" not render "${TS[@]}" --set publicIngress.enabled=true --set publicIngress.host=bot.example.com

# L'identité du pod : un jeton projeté, pour le serveur seulement.
ID=(--set identity.enabled=true --set identity.clientId=cid --set identity.tenantId=tid)
render "${IN[@]}" --set identity.enabled=false >"$T/off.yaml"
check "identité éteinte : le rendu ne change pas" cmp -s "$T/in.yaml" "$T/off.yaml"
# Les conteneurs d'un rendu qui montent le jeton.
holders() { awk '/^        - name: /{c=$3} /identity-token, mountPath/{print c}' "$1" | sort -u | tr '\n' ' '; }
ALL=(--set tools.enabled=true --set mcp.enabled=true --set engine.enabled=true)
render "${IN[@]}" "${ID[@]}" "${ALL[@]}" >"$T/id.yaml"
check "identité : le jeton n'est monté que dans neo (ni tools, ni mcp, ni engine)" test "$(holders "$T/id.yaml")" = "neo "
check "identité : audience d'Azure, une heure" bash -c "grep -q 'audience: \"api://AzureADTokenExchange\"' '$T/id.yaml' && grep -q 'expirationSeconds: 3600' '$T/id.yaml'"
check "identité : le serveur sait où est le jeton" grep -q 'AZURE_FEDERATED_TOKEN_FILE, value: /var/run/secrets/neo-identity/token' "$T/id.yaml"
check "identité : son compte est créé et porté" bash -c "grep -q 'serviceAccountName: neo-identity' '$T/id.yaml' && grep -q '^  name: neo-identity' '$T/id.yaml'"
render "${MODE[@]}" "${ID[@]}" --set tools.mode=agents --set tools.workspace.accessMode=ReadWriteMany >"$T/id.yaml"
check "identité et agents : ni agents ni les pods d'outils n'ont le jeton" test "$(holders "$T/id.yaml")" = "neo "
check "identité et agents : un seul compte, neo-agents" bash -c "grep -q 'serviceAccountName: neo-agents' '$T/id.yaml' && ! grep -q '^  name: neo-identity' '$T/id.yaml'"
SSOID=("${ID[@]}" --set sso.env.OAUTH2_PROXY_PROVIDER=entra-id --set-string sso.env.OAUTH2_PROXY_ENTRA_ID_FEDERATED_TOKEN_AUTH=true)
render "${IN[@]}" "${SSOID[@]}" --set secrets.sso.clientSecret= >"$T/id.yaml"
check "identité et connexion : neo et oauth2-proxy, sans secret du client" bash -c "test \"$(holders "$T/id.yaml")\" = 'neo oauth2-proxy ' && ! grep -q OAUTH2_PROXY_CLIENT_SECRET '$T/id.yaml'"
check "connexion sans secret mais sans identité : refus" not render "${IN[@]}" --set-string sso.env.OAUTH2_PROXY_ENTRA_ID_FEDERATED_TOKEN_AUTH=true
check "identité à moitié : refus" not render "${IN[@]}" --set identity.enabled=true --set identity.clientId=cid
render "${IN[@]}" --set identity.enabled=true --set 'identity.annotations.iam\.gke\.io/gcp-service-account=neo@p.iam' >"$T/id.yaml"
check "identité sans clientId (Google) : un compte annoté, aucun jeton projeté" bash -c "grep -q 'gcp-service-account: neo@p.iam' '$T/id.yaml' && ! grep -q identity-token '$T/id.yaml'"

printf '\n%d ok, %d échec(s)\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
