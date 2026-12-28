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
