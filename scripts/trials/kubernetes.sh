#!/usr/bin/env bash
# Essai du chart Helm et de l'image d'une version publiée sur le cluster jetable de `kubectl` (kind) : installation de la
# version stable précédente, outils isolés compris, mise à jour, désinstallation. Variante `ingress`, jusqu'au serveur : la
# page de connexion d'un vrai fournisseur (SSO) et la variante Tailscale demandent un compte, elles ne sont pas essayées ici.
#
# Usage : NEO_THROWAWAY=1 WHERE=Kubernetes scripts/trials/kubernetes.sh vX.Y.Z[-rc.N] vPRÉCÉDENTE
set -euo pipefail
# shellcheck source=scripts/trials/lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
[ -n "$PREVIOUS" ] || die "la version stable précédente est requise"
case $(kubectl config current-context) in kind-*) ;; *) die "contexte kubectl inattendu : un cluster kind seulement" ;; esac
CHARTS=oci://ghcr.io/nikkoakstd/charts/neo
export NEO_ORIGIN=http://127.0.0.1:19119 NEO_IDENTITY_HEADER=X-Forwarded-Email NEO_TOOLS_UID=65534 # une commande sans réseau tourne dans un espace de noms où son uid (10002) n'a pas de nom
TOOLS=neo # le déploiement où est le démon d'outils
k() { kubectl -n neo "$@"; }

prepare() {
    kubectl create namespace neo
    kubectl label namespace neo pod-security.kubernetes.io/enforce=privileged # les outils en ont besoin
    k create secret generic neo-llm --from-literal=OPEN_ROUTER_KEY=trial
    k create secret generic neo-sso --from-literal=OAUTH2_PROXY_CLIENT_SECRET=trial \
        --from-literal=OAUTH2_PROXY_COOKIE_SECRET="$(head -c 32 /dev/urandom | base64 | tr '+/' '-_')"
    k create configmap model --from-file="$HERE/fake-model.mjs"
    k apply -f - <<YAML
apiVersion: v1
kind: Pod
metadata: { name: model, labels: { app: model } }
spec:
  containers:
    - name: model
      image: node:22-alpine
      command: [node, /model/fake-model.mjs, "$MODEL_PORT", 0.0.0.0]
      volumeMounts: [{ name: model, mountPath: /model }]
  volumes: [{ name: model, configMap: { name: model } }]
---
apiVersion: v1
kind: Service
metadata: { name: model }
spec: { selector: { app: model }, ports: [{ port: $MODEL_PORT }] }
YAML
    cat >"$WORK/values.yaml" <<YAML
variant: ingress
allowedLogins: ["*@example.com"]
llm: { baseUrl: "http://model:$MODEL_PORT/v1", model: trial, apiKeyEnv: OPEN_ROUTER_KEY }
secrets: { llm: { existingSecret: neo-llm }, sso: { existingSecret: neo-sso } }
ingress: { host: neo.example.com }
sso:
  env:
    OAUTH2_PROXY_PROVIDER: github # n'interroge aucun fournisseur au démarrage
    OAUTH2_PROXY_OIDC_ISSUER_URL: ""
    OAUTH2_PROXY_CLIENT_ID: trial
    OAUTH2_PROXY_EMAIL_DOMAINS: example.com
tools: { enabled: true }
YAML
    k wait --for=condition=Ready pod/model --timeout=180s
}
ready() { k rollout status deploy/neo --timeout=300s || { k get pods; k describe pods -l app.kubernetes.io/name=neo | tail -40; k logs deploy/neo --all-containers --tail=30; return 1; }; }
at_most() { [ "$(printf '%s\n%s\n' "${1%%-*}" "$2" | sort -V | tail -1)" = "$2" ]; } # VERSION MAXIMUM
# Jusqu'à la 1.19.0, la sonde de Kubernetes peut tomber dans le cgroup du démon pendant qu'il le prépare : les commandes
# restent alors refusées jusqu'au redémarrage du conteneur. Contourné et DIT pour ces versions, un échec ensuite.
commands_on() { # VERSION
    local why n
    for n in 1 2 3 4 5 6; do
        why=$(k logs "deploy/$TOOLS" -c tools | grep 'are disabled' || true)
        [ -n "$why" ] || return 0
        echo "$why"
        at_most "$1" 1.19.0 || return 1
        row skipped "Commands refused after the start of $1 (try $n)" "known, fixed in the next version: pod restarted. $why"
        k delete pod -l app.kubernetes.io/name=neo --wait
        ready
    done
    return 1
}
in_pod() { is_version "$1" kubectl -n neo exec deploy/neo -c neo -- neo-server; }
install_previous() { helm install neo "$CHARTS" --version "${PREVIOUS#v}" -n neo -f "$WORK/values.yaml"; ready; commands_on "${PREVIOUS#v}"; in_pod "${PREVIOUS#v}"; }
# Une préversion n'a pas de chart publié : celui de ses sources, avec l'image publiée.
chart() { # réglages…
    case $TAG in
        *-rc.*) helm upgrade neo "$ROOT/deploy/helm/neo" -n neo -f "$WORK/values.yaml" --set "image.tag=$VERSION" "$@" ;;
        *) helm upgrade neo "$CHARTS" --version "$VERSION" -n neo -f "$WORK/values.yaml" "$@" ;;
    esac
    ready
}
upgrade() {
    chart
    commands_on "$VERSION"
    in_pod "$VERSION"
}
through_forward() { # commande… : le serveur n'écoute qu'en loopback du pod
    local pid rc=0
    kubectl -n neo port-forward deploy/neo 19119:9119 >"$WORK/forward.log" 2>&1 &
    pid=$!
    wait_server "$NEO_ORIGIN" && wait_tools "$NEO_ORIGIN" && "$@" || rc=$?
    kill "$pid" 2>/dev/null || true
    return "$rc"
}
first_talk() { talk page && talk say before-update && talk tool tool-before-update; }
then_talk() { talk kept before-update tool-before-update && talk tool after-update; }
files_stay() {
    # Jusqu'à la 1.21.1, le chart publié n'a pas de volume pour ces fichiers : celui de ces sources, avec l'image publiée.
    if at_most "$VERSION" 1.21.1; then
        echo "chart de ces sources, image $VERSION"
        helm upgrade neo "$ROOT/deploy/helm/neo" -n neo -f "$WORK/values.yaml" --set "image.tag=$VERSION"
        ready
        commands_on "$VERSION"
    fi
    through_forward talk leave file-before-new-pod
    k delete pod -l app.kubernetes.io/name=neo --wait
    ready
    commands_on "$VERSION"
    through_forward talk left file-after-new-pod
}
# Les outils dans un pod à part, et un pod par sous-agent : les fichiers d'avant suivent, rien ne reste derrière.
agents_apart() {
    local _
    chart --set tools.mode=agents
    k rollout status deploy/neo-tools --timeout=300s
    TOOLS=neo-tools commands_on "$VERSION"
    through_forward talk left file-in-separate-pod
    through_forward talk delegate child-in-its-pod
    for _ in $(seq 30); do
        [ -n "$(k get pods -l app.kubernetes.io/name=neo-agent -o name)" ] || { echo "sous-agent dans son pod, retiré ensuite"; return 0; }
        sleep 1
    done
    echo "un pod de sous-agent est resté"
    return 1
}
# Le compte qui crée ces pods ne peut en créer aucun autre : le pod du chart passe, chaque écart est refusé par le cluster.
only_planned_pods() {
    local as=(kubectl -n neo --as=system:serviceaccount:neo:neo-agents) n=0 name change said
    k get configmap neo-agent-pods -o jsonpath='{.data.default\.json}' >"$WORK/pod.json"
    while IFS='|' read -r name change; do
        node -e "const p=JSON.parse(require('fs').readFileSync('$WORK/pod.json')),s=p.spec,[t,l]=s.containers;p.metadata.name='neo-agent-x';$change;console.log(JSON.stringify(p))" >"$WORK/try.json"
        said=$("${as[@]}" create --dry-run=server -f "$WORK/try.json" 2>&1 || true)
        case "$name:$said" in
            "planned:"*created*) ;;
            "planned:"* | *created*) echo "$name : $said"; return 1 ;;
            *"denied request"*) n=$((n + 1)) ;;
            *) echo "$name, refusé pour une autre raison : $said"; return 1 ;;
        esac
    done <<'PODS'
planned|0
another name|p.metadata.name='evil'
a folder of the node|s.volumes.push({name:'h',hostPath:{path:'/'}})
another secret|s.volumes.push({name:'x',secret:{secretName:'neo-llm'}})
the data of the server|s.volumes.push({name:'x',persistentVolumeClaim:{claimName:'neo-data'}})
another image|t.image='busybox'
another command|t.command=['sh']
another argument|t.args.push('--x')
a command in a probe|t.readinessProbe={exec:{command:['id']}}
a command in another probe|t.livenessProbe={exec:{command:['id']}}
a command at the start|t.lifecycle={postStart:{exec:{command:['id']}}}
the files of the agent over the programs|t.volumeMounts[1].mountPath='/usr/local/bin'
the keys next to the commands|t.volumeMounts.push({name:'link-tls',mountPath:'/k'})
another container|s.initContainers=[{...l,name:'i'}]
privileged|t.securityContext.privileged=true
one more right|t.securityContext.capabilities.add.push('NET_ADMIN')
the network of the node|s.hostNetwork=true
a token|s.automountServiceAccountToken=true
PODS
    ! "${as[@]}" delete pod model --dry-run=server || return 1
    echo "$n autres pods refusés, et la suppression d'un pod voisin"
}
proxy_asks() { # sans connexion, oauth2-proxy montre sa page et ne laisse pas passer
    # Le journal du pod terminé, pas `run --rm -i` : s'il finit avant qu'on s'y attache, la réponse sort deux fois.
    local code
    k run ask --quiet --restart=Never --image=curlimages/curl:8.11.1 -- -s -o /dev/null -w '%{http_code}' -H 'Host: neo.example.com' http://neo/api/sessions
    k wait pod/ask --for=jsonpath='{.status.phase}'=Succeeded --timeout=120s
    code=$(k logs ask)
    k delete pod ask --wait=false
    case $code in 302 | 401 | 403) echo "refusé sans connexion : HTTP $code" ;; *) echo "HTTP $code"; return 1 ;; esac
}
uninstall() {
    helm uninstall neo -n neo --wait
    k get pvc neo-data neo-tools-work
    echo "désinstallé, les données restent"
}

try "Cluster, secrets and model" prepare
try "Install the chart $PREVIOUS, isolated tools on" install_previous
try "Conversation, and approved command in the tools container" through_forward first_talk
try "Upgrade to $TAG" upgrade
try "Conversations kept, tools work" through_forward then_talk
try "The agent's files are still there in a new pod" files_stay
if at_most "$VERSION" 1.21.1; then
    row skipped "Tools in their own pod, a pod for each subagent" "not in $TAG"
else
    try "Tools in their own pod, a pod for each subagent" agents_apart
    try "The cluster refuses any other pod from neo" only_planned_pods
fi
try "Nothing without signing in" proxy_asks
try "Uninstall: the data stays" uninstall
row skipped "Tailscale variant, and a real identity provider" "needs an account"
printf '\nTout est passé : %s\n' "$TRIAL_REPORT"
