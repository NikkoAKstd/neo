# Référence complète — `config.yaml`

`config.yaml` règle le serveur et la CLI. Il est dans le dossier de données : `~/.neo/config.yaml` sur un poste, `/var/lib/neo/config.yaml` sur un serveur Linux, `/data/config.yaml` dans Kubernetes. Il est créé au premier lancement.

La plupart des réglages se changent aussi dans l'interface web (*Réglages*). Les pages ci-dessous expliquent les sections ; [`examples/config.example.yaml`](../examples/config.example.yaml) montre **toutes** les clés avec leur valeur par défaut et leurs limites. Les tests vérifient que cet exemple reste complet.

Des mots reviennent souvent :

- **provider** : le fournisseur qui sert les modèles (OpenRouter, Anthropic, Ollama…) ;
- **plancher de config** : un réglage que l'agent ne peut jamais changer lui-même, seulement un humain ;
- **profil** (ou *agent*) : une personnalité avec ses propres réglages, sa mémoire et ses droits ;
- **tour** : un message de vous et tout ce que l'agent fait pour y répondre.

> **Règle d'or** : **Jamais de secrets** dans `config.yaml`. Les clés API vont dans `.env` (0600) et sont référencées par leur nom de variable via `*_env`.

## Sections

<!-- Anciennes ancres : un lien vers une section déplacée arrive ici. -->
<a id="auth--authentification--accès"></a><a id="interface--ce-que-linterface-web-montre"></a><a id="profiles--profils"></a><a id="registries--registres-de-paquets-dentreprise"></a><a id="deployment-database-audit-metrics-db_backup-retention-enterprise--modes-de-déploiement"></a><a id="backup--sauvegarde-vers-un-dépôt-git-privé"></a><a id="update--mises-à-jour"></a><a id="telemetry--traces-et-export-opentelemetry"></a><a id="providers--providers-de-modèles"></a><a id="default_provider--le-provider-par-défaut"></a><a id="fallback--modèles-de-secours-et-limites-de-débit"></a><a id="llm--modèle--provider-ancienne-forme"></a><a id="quel-effort-est-envoyé"></a><a id="model_ranking--classement-des-modèles-par-capacité"></a><a id="modelsaliasmax_output_tokens--la-plus-longue-réponse"></a><a id="routing--un-modèle-par-usage"></a><a id="routingauto--routage-automatique-par-difficulté"></a><a id="budget--plafonds-de-consommation"></a><a id="compressionprune_tool_results--longues-conversations-allégées"></a><a id="compressionresume_idle_minutes--reprise-économe"></a><a id="tools--outils-isolés"></a><a id="approvals--quand-demander-un-accord"></a><a id="harnais-sous-un-uid-dédié-engines"></a><a id="web--outils-web"></a><a id="webbrowser--un-navigateur-pour-lagent"></a><a id="computer--écran-souris-et-clavier"></a><a id="delegation--sous-agents"></a><a id="memory--mémoire-persistante"></a><a id="semantic--recherche-par-le-sens"></a><a id="skills--skills"></a><a id="plugins--plugins"></a><a id="mcp--model-context-protocol"></a><a id="code-mode-toolsmcp_code_mode"></a><a id="mcp_servers--définition-des-serveurs-mcp"></a><a id="client-oauth-dun-serveur-mcp_serversnomoauth"></a><a id="outils-mcp--par-outil-et-par-agent"></a><a id="http_tools--outils-http-dun-profil-profilconfigyaml"></a><a id="code--mode-code-sessions-sur-un-dépôt-github-ou-gitlab"></a><a id="cron--tâches-planifiées"></a><a id="automations--sur-événement-faire-sans-modèle"></a><a id="api--api-pour-dautres-programmes"></a><a id="chat--slack-et-teams"></a>

Chaque page couvre quelques sections du fichier :

| Page | Sections de `config.yaml` |
|---|---|
| [Réglages du serveur](config/server.md) | [`auth`](config/server.md#auth--authentification--accès) · [`interface`](config/server.md#interface--ce-que-linterface-web-montre) · [`profiles`](config/server.md#profiles--profils) · [`registries`](config/server.md#registries--registres-de-paquets-dentreprise) |
| [Exploiter le serveur](config/operations.md) | [`deployment`, `database`, `audit`, `metrics`, `db_backup`, `retention`, `enterprise`](config/operations.md#deployment-database-audit-metrics-db_backup-retention-enterprise--modes-de-déploiement) · [`backup`](config/operations.md#backup--sauvegarde-vers-un-dépôt-git-privé) · [`update`](config/operations.md#update--mises-à-jour) · [`telemetry`](config/operations.md#telemetry--traces-et-export-opentelemetry) |
| [Providers](config/providers.md) | [`providers`](config/providers.md#providers--providers-de-modèles) · [`default_provider`](config/providers.md#default_provider--le-provider-par-défaut) · [`fallback`](config/providers.md#fallback--modèles-de-secours-et-limites-de-débit) · [`llm`](config/providers.md#llm--modèle--provider-ancienne-forme) |
| [Modèles et effort de raisonnement](config/models.md) | [Quel effort est envoyé](config/models.md#quel-effort-est-envoyé) · [`model_ranking`](config/models.md#model_ranking--classement-des-modèles-par-capacité) · [`models.<alias>.max_output_tokens`](config/models.md#modelsaliasmax_output_tokens--la-plus-longue-réponse) |
| [Choisir le modèle selon l'usage](config/routing.md) | [`routing`](config/routing.md#routing--un-modèle-par-usage) · [`routing.auto`](config/routing.md#routingauto--routage-automatique-par-difficulté) |
| [Limiter la dépense](config/spending.md) | [`budget`](config/spending.md#budget--plafonds-de-consommation) · [`compression.prune_tool_results`](config/spending.md#compressionprune_tool_results--longues-conversations-allégées) · [`compression.resume_idle_minutes`](config/spending.md#compressionresume_idle_minutes--reprise-économe) |
| [Outils et accords](config/tools.md) | [`tools`](config/tools.md#tools--outils-isolés) · [`approvals`](config/tools.md#approvals--quand-demander-un-accord) · [Harnais sous un uid dédié (`engines`)](config/tools.md#harnais-sous-un-uid-dédié-engines) |
| [Web, navigateur et écran](config/web-and-screen.md) | [`web`](config/web-and-screen.md#web--outils-web) · [`web.browser`](config/web-and-screen.md#webbrowser--un-navigateur-pour-lagent) · [`computer`](config/web-and-screen.md#computer--écran-souris-et-clavier) |
| [Sous-agents, mémoire et skills](config/agents.md) | [`delegation`](config/agents.md#delegation--sous-agents) · [`memory`](config/agents.md#memory--mémoire-persistante) · [`semantic`](config/agents.md#semantic--recherche-par-le-sens) · [`skills`](config/agents.md#skills--skills) · [`plugins`](config/agents.md#plugins--plugins) |
| [Serveurs MCP et outils HTTP](config/mcp.md) | [`mcp`](config/mcp.md#mcp--model-context-protocol) · [Code Mode (`tools.mcp_code_mode`)](config/mcp.md#code-mode-toolsmcp_code_mode) · [`mcp_servers`](config/mcp.md#mcp_servers--définition-des-serveurs-mcp) · [Client OAuth d'un serveur (`mcp_servers.<nom>.oauth`)](config/mcp.md#client-oauth-dun-serveur-mcp_serversnomoauth) · [Outils MCP : par outil et par agent](config/mcp.md#outils-mcp--par-outil-et-par-agent) · [`http_tools`](config/mcp.md#http_tools--outils-http-dun-profil-profilconfigyaml) |
| [mode Code](config/code.md) | [`code` : mode Code](config/code.md) |
| [Automatisation et autres programmes](config/automation.md) | [`cron`](config/automation.md#cron--tâches-planifiées) · [`automations`](config/automation.md#automations--sur-événement-faire-sans-modèle) · [`api`](config/automation.md#api--api-pour-dautres-programmes) · [`chat`](config/automation.md#chat--slack-et-teams) |

## Structure générale

```yaml
# Exemple minimal
auth:
  allowed_logins: ["vous@example.com"]
llm:
  base_url: https://openrouter.ai/api/v1
  api_key_env: OPEN_ROUTER_KEY        # le NOM de la variable, pas la clé
  model: openai/gpt-4o-mini
```

Le fichier est vérifié au démarrage. Une clé inconnue ou une valeur hors limites empêche le serveur de démarrer, avec un message qui la nomme. `neo config validate` fait la même vérification.

## Variables d'environnement (`.env`)

Fichier **0600**, jamais commité. Exemple :

```bash
# .env
OPEN_ROUTER_KEY=sk-or-v1-...
TAVILY_API_KEY=tvly-...
NOTES_API_KEY=...
MCP_TOKEN=...
```

Toute clé référencée par `*_env` ou `${VAR}` dans `config.yaml` **doit** exister ici.

## Priorité des sources

1. **Valeurs par défaut** de neo
2. **`config.yaml`** (fichier)
3. **Variables d'env** (pour secrets seulement, via `*_env` / `${VAR}`)
4. **CLI `neo config set`** → écrit dans `config.yaml` (atomique, backup `.bak`)

## Validation & diagnostic

```bash
# Vérifier que config.yaml se charge
neo config validate

# Voir le fichier (les clés n'y sont pas : elles sont dans .env)
neo config show

# Voir la valeur effective d'un réglage
neo config get tools.shell.timeout_s

# Changer une valeur (écrit dans config.yaml)
neo config set tools.shell.timeout_s 120
```

## Exemple : un serveur avec outils, web et tâches planifiées

```yaml
auth:
  allowed_logins: ["alice@example.com", "bob@example.com"]

providers:
  openrouter:
    kind: openai-compatible
    base_url: https://openrouter.ai/api/v1
    api_key_env: OPEN_ROUTER_KEY
models:
  rapide:
    provider: openrouter
    model: openai/gpt-4o-mini
default_provider: openrouter
default_model: rapide

tools:
  enabled: true
  network:
    mode: allowlist
    allow: ["@registries"]

web:
  search:
    provider: tavily
    api_key_env: TAVILY_API_KEY

cron:
  enabled: true
approvals:
  cron_mode: deny          # une tâche planifiée n'attend pas de carte

mcp:
  enabled: true
mcp_servers:
  notes:
    command: /usr/bin/python3
    args: ["/opt/mcp/notes.py", "--stdio"]
    env:
      API_KEY: "${NOTES_API_KEY}"
    require_approval: true
```

`tools.network` demande aussi un réglage du démon : voir [réseau et paquets](administration/network-and-packages.md).

## Clés obsolètes / refusées

| Clé | Raison | Remplacement |
|-----|--------|--------------|
| `tools.workspace_quota_mb` | Quota géré par `--quota-bytes` dans l'unité systemd du démon | `systemctl edit neo-tools` |
| `web.enabled` | N'existe pas | rien : voir [quand les outils web sont offerts](config/web-and-screen.md#web--outils-web) |
| `llm.api_key` | Secret en clair interdit | `llm.api_key_env` + `.env` |
| `mcp_servers.*.env` valeurs en clair | Secrets interdits | `${VAR}` résolu depuis `.env` |

## Pages liées

- [Outils isolés](administration/isolated-tools.md), [serveurs MCP](administration/mcp-servers.md), [dossiers de l'hôte](administration/host-folders.md)
- [Mode entreprise](enterprise.md), [haute disponibilité](high-availability.md)
- [Skills, MCP et mémoire](skills.md)
- [Modèles de menace](contributing/security/README.md)
