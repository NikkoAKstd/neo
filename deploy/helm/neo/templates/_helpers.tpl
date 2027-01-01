{{/* Vérifie les valeurs : mieux vaut refuser ici qu'installer un pod qui refuse tout le monde. */}}
{{- define "neo.check" -}}
{{- if not (has .Values.variant (list "tailscale" "ingress")) -}}
{{- fail "variant: choose \"tailscale\" or \"ingress\"" -}}
{{- end -}}
{{- if and (not .Values.config) (not .Values.allowedLogins) -}}
{{- fail "allowedLogins: list who may sign in (an empty list refuses everyone)" -}}
{{- end -}}
{{- if and (eq .Values.variant "tailscale") (not .Values.secrets.tailscale.existingSecret) (not .Values.secrets.tailscale.authKey) -}}
{{- fail "secrets.tailscale: give existingSecret or authKey" -}}
{{- end -}}
{{- if and (not .Values.secrets.llm.existingSecret) (not .Values.secrets.llm.env) -}}
{{- fail "secrets.llm: give existingSecret or env" -}}
{{- end -}}
{{- if eq .Values.variant "ingress" -}}
{{- if not .Values.ingress.host -}}{{- fail "ingress.host: the public name of neo" -}}{{- end -}}
{{- if .Values.publicIngress.enabled -}}
{{- if not .Values.publicIngress.host -}}{{- fail "publicIngress.host: the name Microsoft calls" -}}{{- end -}}
{{- if eq (lower .Values.publicIngress.host) (lower .Values.ingress.host) -}}
{{- fail "publicIngress.host: another name than ingress.host, or every path would be public" -}}
{{- end -}}
{{- end -}}
{{- if include "neo.ssoIdentity" . -}}
{{- if not (and .Values.identity.enabled .Values.identity.clientId) -}}
{{- fail "sso.env.OAUTH2_PROXY_ENTRA_ID_FEDERATED_TOKEN_AUTH: needs identity.enabled, identity.clientId and identity.tenantId" -}}
{{- end -}}
{{- if and (not .Values.secrets.sso.existingSecret) (not .Values.secrets.sso.cookieSecret) -}}
{{- fail "secrets.sso: give existingSecret, or cookieSecret" -}}
{{- end -}}
{{- else if and (not .Values.secrets.sso.existingSecret) (or (not .Values.secrets.sso.clientSecret) (not .Values.secrets.sso.cookieSecret)) -}}
{{- fail "secrets.sso: give existingSecret, or both clientSecret and cookieSecret" -}}
{{- end -}}
{{- end -}}
{{- if and .Values.publicIngress.enabled (ne .Values.variant "ingress") -}}
{{- fail "publicIngress: only with variant ingress" -}}
{{- end -}}
{{- if and .Values.identity.enabled (ne (empty .Values.identity.clientId) (empty .Values.identity.tenantId)) -}}
{{- fail "identity: clientId and tenantId go together" -}}
{{- end -}}
{{- end -}}

{{/* L'identité du pod : le compte qu'il porte, le jeton projeté, et qui l'utilise. */}}
{{- define "neo.serviceAccount" -}}
{{- if and .Values.identity.enabled .Values.identity.serviceAccountName -}}
{{- .Values.identity.serviceAccountName -}}
{{- else if and .Values.tools.enabled (eq .Values.tools.mode "agents") -}}
neo-agents
{{- else if .Values.identity.enabled -}}
neo-identity
{{- else -}}
default
{{- end -}}
{{- end -}}

{{/* "1" : un jeton est projeté (Azure). Sans clientId, seul le compte sert (Google : serveur de métadonnées). */}}
{{- define "neo.identityToken" -}}
{{- if and .Values.identity.enabled .Values.identity.clientId -}}1{{- end -}}
{{- end -}}

{{- define "neo.ssoIdentity" -}}
{{- if and (eq .Values.variant "ingress") (eq (toString (default "" .Values.sso.env.OAUTH2_PROXY_ENTRA_ID_FEDERATED_TOKEN_AUTH)) "true") -}}1{{- end -}}
{{- end -}}

{{- define "neo.identityEnv" -}}
- { name: AZURE_CLIENT_ID, value: {{ .Values.identity.clientId | quote }} }
- { name: AZURE_TENANT_ID, value: {{ .Values.identity.tenantId | quote }} }
- { name: AZURE_AUTHORITY_HOST, value: {{ .Values.identity.authorityHost | quote }} }
- { name: AZURE_FEDERATED_TOKEN_FILE, value: /var/run/secrets/neo-identity/token }
{{- end -}}

{{/* Les modes des outils. */}}
{{- define "neo.checkTools" -}}
{{- $t := .Values.tools -}}
{{- if $t.enabled -}}
{{- if not (has $t.mode (list "sidecar" "separate" "profiles" "agents")) -}}
{{- fail "tools.mode: sidecar, separate, profiles or agents" -}}
{{- end -}}
{{- if and $t.profiles (not (has $t.mode (list "profiles" "agents"))) -}}
{{- fail "tools.profiles: only with tools.mode profiles or agents" -}}
{{- end -}}
{{- if and (eq $t.mode "profiles") (not $t.profiles) -}}
{{- fail "tools.profiles: list the profiles that get a pod (or choose tools.mode separate)" -}}
{{- end -}}
{{- range $t.profiles -}}
{{- if or (not (regexMatch "^[a-z0-9]([a-z0-9-]{0,18}[a-z0-9])?$" (toString .))) (eq (toString .) "default") -}}
{{- fail (printf "tools.profiles: %q: a-z, 0-9 and -, at most 20 characters, and not default (it always has a pod)" (toString .)) -}}
{{- end -}}
{{- end -}}
{{- if and (eq $t.mode "agents") (not $t.workspace.persistent) -}}
{{- fail "tools.mode agents: sub-agents share the files of the conversation, keep tools.workspace.persistent" -}}
{{- end -}}
{{- if and (ne $t.mode "sidecar") (ne (empty $t.link.toolsSecret) (empty $t.link.serverSecret)) -}}
{{- fail "tools.link: give both toolsSecret and serverSecret, or neither" -}}
{{- end -}}
{{- if and (eq $t.mode "agents") (lt ($t.agents.max | int) 1) -}}
{{- fail "tools.agents.max: at least 1" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{/* Les deux bouts de la liaison entre les pods : ni root, ni capacité, ni fichier modifiable. */}}
{{- define "neo.linkSecurity" -}}
runAsUser: 10001
runAsGroup: 10001
runAsNonRoot: true
allowPrivilegeEscalation: false
readOnlyRootFilesystem: true
capabilities:
  drop: [ALL]
seccompProfile:
  type: RuntimeDefault
{{- end -}}
{{- define "neo.linkResources" -}}
requests: { cpu: 10m, memory: 16Mi }
limits: { memory: 64Mi }
{{- end -}}
{{- define "neo.linkArgs" -}}
["--port", "7443", "--target", "/run/neo/tools.sock", "--tls", "/etc/neo-link"]
{{- end -}}

{{/* Le volume de l'espace de travail d'un profil (dict "root" $ "profile" …). */}}
{{- define "neo.workspaceClaim" -}}
{{- if eq .profile "default" -}}
{{ .root.Values.tools.workspace.existingClaim | default "neo-tools-work" }}
{{- else -}}
neo-tools-work-{{ .profile }}
{{- end -}}
{{- end -}}

{{/* Un pod d'outils (dict "root" $ "profile" … "resources" … "agent" bool) : le démon, et le bout de la liaison. Pas de
fsGroup : le démon prend lui-même possession de son volume, et le kubelet n'a pas à en parcourir tous les fichiers. */}}
{{- define "neo.secretsFolder" -}}
{{- if or .Values.secrets.folder.secretName .Values.secrets.folder.secretProviderClass }}true{{ end }}
{{- end -}}

{{- define "neo.toolsPodSpec" -}}
automountServiceAccountToken: false
enableServiceLinks: false
terminationGracePeriodSeconds: 10
# Le groupe de la socket : la sonde du conteneur `tools` tourne en root sans aucun passe-droit sur les fichiers.
securityContext:
  supplementalGroups: [10001]
{{- if .agent }}
restartPolicy: Always
# Au-delà de la durée d'un sous-agent (4 h au plus) : un pod oublié finit par s'arrêter.
activeDeadlineSeconds: 16200
{{- end }}
{{- with .root.Values.nodeSelector }}
nodeSelector: {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .root.Values.tolerations }}
tolerations: {{- toYaml . | nindent 2 }}
{{- end }}
{{- if and .agent (ne .root.Values.tools.workspace.accessMode "ReadWriteMany") }}
# Le volume n'est monté que sur un nœud : celui du pod d'outils de ce profil.
affinity:
  podAffinity:
    requiredDuringSchedulingIgnoredDuringExecution:
      - topologyKey: kubernetes.io/hostname
        labelSelector:
          matchLabels:
            app.kubernetes.io/name: neo-tools
            neo/profile: {{ .profile | quote }}
{{- end }}
containers:
  {{- include "neo.toolsContainer" (dict "root" .root "resources" .resources "agent" .agent) | nindent 2 }}
  - name: link
    image: {{ include "neo.image" .root }}
    imagePullPolicy: {{ .root.Values.image.pullPolicy }}
    command: [/usr/local/bin/neo-link, serve]
    args: {{ include "neo.linkArgs" .root }}
    securityContext: {{- include "neo.linkSecurity" .root | nindent 6 }}
    resources: {{- include "neo.linkResources" .root | nindent 6 }}
    volumeMounts:
      - { name: tools-run, mountPath: /run/neo }
      - { name: link-tls, mountPath: /etc/neo-link, readOnly: true }
volumes:
  - name: tools-run
    emptyDir: { medium: Memory, sizeLimit: 1Mi }
  - name: tools-tmp
    emptyDir: { sizeLimit: 512Mi }
  - name: link-tls
    secret:
      secretName: {{ .root.Values.tools.link.toolsSecret | default "neo-link-tools" }}
  - name: tools-work
    {{- if include "neo.workspaceKept" .root }}
    persistentVolumeClaim:
      claimName: {{ include "neo.workspaceClaim" (dict "root" .root "profile" .profile) }}
    {{- else }}
    emptyDir: { sizeLimit: {{ .root.Values.tools.workspace.size }} }
    {{- end }}
{{- end -}}

{{- define "neo.image" -}}
{{ .Values.image.repository }}:{{ .Values.image.tag | default .Chart.AppVersion }}
{{- end -}}

{{- define "neo.llmSecret" -}}
{{ .Values.secrets.llm.existingSecret | default "neo-llm" }}
{{- end -}}

{{/* Le conteneur du démon d'outils (dict "root" $ "resources" …), le même dans les quatre modes. */}}
{{- define "neo.toolsContainer" -}}
# Le démon d'outils : ses commandes tournent ICI, dans un conteneur à part (son système de fichiers, sans /data, sans
# les secrets du serveur), sous un autre uid (10002) et sans aucune capacité une fois lancé. Pour la raison de chaque
# droit : deploy/docker/tools-entrypoint.sh.
- name: tools
  image: {{ include "neo.image" .root }}
  imagePullPolicy: {{ .root.Values.image.pullPolicy }}
  command: [/usr/local/bin/neo-tools-entrypoint]
  # deny (défaut) : aucun réseau pour les commandes. allowlist : les hôtes de `tools.network.allow`.
  env:
    - { name: TOOLS_NETWORK_MODE, value: {{ .root.Values.tools.network.mode | quote }} }
  args:
    - --quota-bytes
    - {{ include "neo.workspaceBytes" .root | quote }}
    {{- if eq .root.Values.tools.network.mode "allowlist" }}
    {{- range .root.Values.tools.network.allow }}
    - --network-allow
    - {{ . | quote }}
    {{- end }}
    {{- with .root.Values.tools.network.proxy }}
    - --network-proxy
    - {{ . | quote }}
    {{- end }}
    {{- range .root.Values.tools.network.noProxy }}
    - --network-no-proxy
    - {{ . | quote }}
    {{- end }}
    {{- range .root.Values.tools.network.internal }}
    - --network-internal
    - {{ . | quote }}
    {{- end }}
    {{- end }}
  securityContext:
    runAsUser: 0
    runAsNonRoot: false
    allowPrivilegeEscalation: true # exigé par Kubernetes avec CAP_SYS_ADMIN ; no_new_privs est posé par l'entrypoint
    readOnlyRootFilesystem: true
    seccompProfile:
      type: Unconfined
    appArmorProfile:
      type: Unconfined
    capabilities:
      drop: [ALL]
      add: [SYS_ADMIN, CHOWN, SETUID, SETGID, SETPCAP]
  {{- $resources := default (dict "requests" (dict "cpu" "100m" "memory" "128Mi") "limits" (dict "memory" "1Gi")) .resources }}
  resources: {{- toYaml $resources | nindent 4 }}
  readinessProbe:
    exec:
      command: [test, -S, /run/neo/tools.sock]
    periodSeconds: {{ if .agent }}1{{ else }}10{{ end }}
  volumeMounts:
    - { name: tools-run, mountPath: /run/neo }
    - { name: tools-work, mountPath: /var/lib/neo-tools }
    - { name: tools-tmp, mountPath: /tmp }
{{- end -}}

{{/* "true" quand l'espace de travail des outils est sur un volume. À deux pods (postgresHa) il faut un volume
ReadWriteMany, que le cluster n'a pas forcément : seulement s'il est désigné, sinon la mise à jour attendrait un volume
impossible. Dans les autres modes, un seul pod d'outils le monte. */}}
{{- define "neo.workspaceKept" -}}
{{- $w := .Values.tools.workspace -}}
{{- if and .Values.tools.enabled $w.persistent (or (ne .Values.tools.mode "sidecar") (not .Values.postgresHa.enabled) $w.className $w.existingClaim) -}}true{{- end -}}
{{- end -}}

{{/* tools.workspace.size en octets, pour le quota des outils de fichiers. */}}
{{- define "neo.workspaceBytes" -}}
{{- $size := toString .Values.tools.workspace.size -}}
{{- if not (regexMatch "^[1-9][0-9]*(Mi|Gi|Ti)$" $size) -}}
{{- fail (printf "tools.workspace.size: a whole number of Mi, Gi or Ti, such as 10Gi (got %q)" $size) -}}
{{- end -}}
{{- $unit := get (dict "Mi" 1048576 "Gi" 1073741824 "Ti" 1099511627776) (regexFind "[MGT]i$" $size) -}}
{{- mul (regexFind "^[0-9]+" $size | int64) (int64 $unit) -}}
{{- end -}}

{{- define "neo.labels" -}}
app.kubernetes.io/name: neo
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{/* Le config.yaml de départ. */}}
{{- define "neo.config" -}}
{{- if .Values.config -}}
{{ .Values.config }}
{{- else -}}
{{- $auth := dict "allowed_logins" .Values.allowedLogins -}}
{{- if eq .Values.variant "ingress" -}}{{- $_ := set $auth "identity_header" "x-forwarded-email" -}}{{- end -}}
{{- $c := dict "auth" $auth "server" (dict "listen" "127.0.0.1:9119") "llm" (dict "base_url" .Values.llm.baseUrl "model" .Values.llm.model "api_key_env" .Values.llm.apiKeyEnv) -}}
{{- if .Values.tools.enabled -}}{{- $_ := set $c "tools" (dict "enabled" true "socket" "/run/neo/tools.sock") -}}{{- end -}}
{{- if .Values.mcp.enabled -}}{{- $_ := set $c "mcp" (dict "enabled" true "socket" "/run/neo-mcp/mcp.sock" "allow_launchers" .Values.mcp.allowLaunchers) -}}{{- end -}}
{{- if .Values.engine.enabled -}}{{- $_ := set $c "engines" (dict "sandbox" true) -}}{{- end -}}
{{- if .Values.postgresHa.enabled -}}{{- $_ := set $c "database" (dict "url_env" "NEO_DATABASE_URL") -}}{{- end -}}
{{ toYaml $c }}
{{- end -}}
{{- end -}}
