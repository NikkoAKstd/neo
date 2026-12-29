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
printf '\n%d ok, %d échec(s)\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
