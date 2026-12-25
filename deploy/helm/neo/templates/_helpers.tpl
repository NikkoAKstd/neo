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
{{- if and (not .Values.secrets.sso.existingSecret) (or (not .Values.secrets.sso.clientSecret) (not .Values.secrets.sso.cookieSecret)) -}}
{{- fail "secrets.sso: give existingSecret, or both clientSecret and cookieSecret" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "neo.image" -}}
{{ .Values.image.repository }}:{{ .Values.image.tag | default .Chart.AppVersion }}
{{- end -}}

{{- define "neo.llmSecret" -}}
{{ .Values.secrets.llm.existingSecret | default "neo-llm" }}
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
