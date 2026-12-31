# Serveurs MCP et outils HTTP

Relier l'agent à d'autres services. [Toutes les sections](../config.md).

## `mcp` — Model Context Protocol

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Activer MCP (nécessite `neo-mcp.service` pour stdio) |
| `socket` | `String` | `"/run/neo/mcp.sock"` | Socket démon MCP |
| `max_live` | `u8` | `2` | Serveurs stdio max simultanés (1..2) |
| `idle_timeout_s` | `u32` | `300` | Arrêt inactivité stdio (60..3600) |
| `acquire_timeout_s` | `u32` | `30` | Timeout acquisition serveur (5..60) |
| `init_timeout_s` | `u32` | `30` | Timeout init serveur (5..120) |
| `call_timeout_s` | `u32` | `120` | Timeout appel outil (5..600) |
| `memory_max_mb` | `u32` | `128` | RAM max par serveur stdio (64..256) |
| `allow_launchers` | `bool` | `false` | Autoriser `npx`, `uvx`, etc. (hygiène, pas frontière) |
| `require_isolation` | `bool` | `false` | `true` = un serveur stdio ne démarre que si le noyau le sépare [entièrement des autres](../administration/mcp-servers.md#8-isolation-entre-serveurs) (Linux 6.12) |
| `npm_packages` | `[string]` | `[]` | Paquets npm permis par `npx -y <paquet>@x.y.z` (version `x.y.z` stricte, rien d'autre) sans `allow_launchers` ; se remplit depuis Réglages › MCP › « Ajouter un serveur npm » (`POST /api/mcp/npm-install`). Le démon MCP ne voit pas cette liste : il accepte cette forme exacte, la liste est appliquée par le serveur |
| `max_schema_bytes_per_session` | `u32` | `24576` | Ce que les schémas d'outils MCP envoyés à chaque tour peuvent peser par session (4096..65536). Les serveurs se servent dans l'ordre alphabétique ; **un serveur qui ne tient plus est chargé à la demande** : ses outils ne sont pas envoyés, l'agent les trouve avec `tool_search` et les appelle avec `tool_call` (mêmes approbations). Le relever évite ce détour mais coûte des jetons à chaque tour. Ne touche que les nouvelles conversations. |

### Code Mode (`tools.mcp_code_mode`)

Défaut `false`. Activé, un script d'`execute_code` (Python) appelle les outils MCP de sa session avec `neo_tools.mcp_call("mcp__serveur__outil", **args)` (noms et paramètres via `tool_search`) : il enchaîne plusieurs appels, filtre les résultats en code et n'imprime que l'utile, au lieu d'un tour de modèle par appel. Chaque appel suit la politique d'un appel du modèle : outils figés de la session, carte d'approbation marquée `via execute_code` (donc `require_approval` des serveurs, forcé pour les plugins, reste respecté), plafond de sortie ; 50 appels par script. Un sous-agent n'y a jamais accès. Redémarrage nécessaire.

## `mcp_servers` — Définition des serveurs MCP

Où les serveurs sont définis. On les écrit dans `config.yaml`, ou, en **administrateur**, depuis Réglages → MCP (« Ajouter un serveur MCP », bouton « Supprimer » par serveur ; `POST /api/mcp/servers`, `PUT|DELETE /api/mcp/servers/{nom}`). La WebUI écrit la même entrée, validée comme au démarrage (https seulement pour une URL, en-têtes et `env` en `${SECRET}`, chemin absolu pour une commande, lanceurs `npx`/`uvx` refusés sans `mcp.allow_launchers`).

Une **commande** lance un programme sur l'hôte : elle exige la case « Je confirme » (`confirm_command`). Tout est consigné au journal d'audit (`mcp.server.add|update|delete`) et prend effet pour les nouvelles conversations.

```yaml
mcp_servers:
  mon-serveur-stdio:
    command: "/usr/bin/python3"
    args: ["/opt/mcp/mon-serveur.py", "--stdio"]
    env:
      API_KEY: "${MON_API_KEY}"     # ${NOM} lu dans .env
    require_approval: true          # carte par appel (false = pas de carte)

  mon-serveur-http:
    url: "https://mcp.example.com/mcp"   # HTTPS obligatoire
    headers:
      Authorization: "Bearer ${MCP_TOKEN}"
    tools:
      include: []     # [] = tous, sinon liste outils autorisés
      exclude: []     # outils à exclure
      ask: []         # outils qui demandent à chaque appel
      allow: []       # outils appelés sans carte
```

| Clé | Type | Requis | Description |
|-----|------|--------|-------------|
| `command` | `String` | stdio | Binaire à lancer |
| `args` | `Vec<String>` | stdio | Arguments |
| `env` | `Map<String,String>` | non | Variables d'env (avec `${VAR}` résolu depuis `.env`) |
| `require_approval` | `bool` | non | `true` = carte par appel |
| `url` | `String` | HTTP | URL endpoint MCP (HTTPS) |
| `headers` | `Map<String,String>` | non | Headers HTTP (avec `${VAR}`) |
| `tools.include` | `Vec<String>` | non | Outils à exposer ([] = tous) |
| `tools.exclude` | `Vec<String>` | non | Outils à cacher |
| `tools.ask` | `Vec<String>` | non | Outils qui affichent une carte à chaque appel, quoi que dise `require_approval` ; « toujours » n'est pas proposé |
| `tools.allow` | `Vec<String>` | non | Outils appelés sans carte (`exclude`, puis `ask`, l'emportent ; ignoré pour un plugin) |
| `network` | `bool` | non | stdio seulement : `false` = lancé sans aucun réseau, ou pas du tout (`true` par défaut) |
| `files.read` | `Vec<String>` | non | stdio seulement : les seuls [dossiers](../administration/mcp-servers.md#les-dossiers-dun-serveur) qu'il lit en plus du sien et de ceux du système (absent = ce que lit le compte du service) |
| `files.write` | `Vec<String>` | non | stdio seulement : dossiers où il écrit aussi, là où le service peut écrire (jamais pour un plugin) |

Quelle règle l'emporte, et ce qui se passe quand un droit est retiré : [droits des serveurs et des outils MCP](../administration/mcp-permissions.md).

> **Préférer HTTP à stdio** : pas de mémoire locale, pas de processus à nous, isolation naturelle. Voir `docs/fr/contributing/security/threat-model-skills-mcp-memory.md`.

### Client OAuth d'un serveur (`mcp_servers.<nom>.oauth`)

Pour un serveur `auth: oauth`, Neo enregistre par défaut lui-même un client chez le fournisseur (enregistrement dynamique). Les fournisseurs qui n'en offrent pas (**Gmail / Google Workspace** : `https://gmailmcp.googleapis.com/mcp/v1`) exigent un client créé à la main (type « Application Web », adresse de retour `<adresse publique>/api/mcp/oauth/callback`). On le déclare ici ; le secret n'est **jamais** dans la configuration : seul le nom de la variable (`.env` ou coffre).

```yaml
mcp:
  oauth:
    redirect_base: "https://neo.exemple.fr"
    allowed_hosts: [accounts.google.com, oauth2.googleapis.com, www.googleapis.com]
mcp_servers:
  gmail:
    url: "https://gmailmcp.googleapis.com/mcp/v1"
    auth: oauth
    oauth:
      client_id: "123-abc.apps.googleusercontent.com"
      client_secret_env: GMAIL_CLIENT_SECRET     # GMAIL_CLIENT_SECRET=… dans .env
      scope: "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose"
      offline: true                              # access_type=offline + prompt=consent
```

| Clé | Défaut | Description |
|-----|--------|-------------|
| `grant` | `authorization_code` | `authorization_code` (navigateur, PKCE, bouton « Autoriser ») ou `client_credentials` (aucun navigateur : « Autoriser » obtient le jeton tout de suite, il est redemandé à l'expiration ; pour un accès machine à machine, pas pour une boîte mail) |
| `client_id` | requis | Identifiant du client |
| `client_secret_env` | `null` | Nom de la variable du secret ; requis pour `client_credentials` |
| `scope` | `null` | Permissions demandées, séparées par des espaces |
| `offline` | `false` | Jeton de rafraîchissement durable (Google) ; `authorization_code` seulement |
| `token_url` | `null` | Point d'accès de jetons en https ; sinon découvert (son hôte doit être dans `mcp.oauth.allowed_hosts`) |
| `send_resource` | `true` | Envoie `resource` (RFC 8707) ; à couper si le fournisseur le refuse |

Au clic sur **Autoriser**, les hôtes que la connexion du serveur réclame sont ajoutés d'eux-mêmes à `mcp.oauth.allowed_hosts` (huit au plus, consigné au journal d'audit) : ajouter un serveur est un geste de l'administrateur, qui lui fait confiance pour désigner où se connecter (et où envoyer le secret du client). Les adresses privées restent refusées.

WebUI : Réglages → MCP, « Client OAuth » sous le serveur (`GET|PUT /api/mcp/servers/{nom}/oauth`, jamais de secret rendu, consigné `mcp.server.oauth_client`). Le champ masqué « Secret du client » range la valeur dans le coffre chiffré (`PUT /api/env`), sous `MCP_<SERVEUR>_CLIENT_SECRET` si aucun nom n'est donné ; le secret est pris en compte sans redémarrage.

Le coffre exige une clé (`vault.key_file` : fichier en 0600 hors du dossier de données, contenant 32 octets en base64 ; ou la variable `NEO_VAULT_KEY`) ; une variable de même nom dans `.env` reste prioritaire. Un client déclaré ne réutilise pas les jetons d'un autre client et son secret n'est pas recopié avec les jetons.

# Outils MCP : par outil et par agent

Trois niveaux, du plus large au plus étroit ; un outil n'est proposé à un agent que si les trois le laissent passer.

1. **Par outil, pour tous** : `mcp_servers.<serveur>.tools.exclude: [outil, …]` (ou `include`). WebUI : Réglages › MCP, les interrupteurs sous chaque serveur (la liste vient du dernier « Tester »).
2. **Par agent, décidé par l'administrateur** : `mcp.agent_tools.<agent>: ["serveur/outil", "serveur/*"]`. Un agent absent de la table a tous les outils restants. WebUI : Réglages › MCP, « Limites et sécurité des serveurs MCP » (réglage JSON `mcp.agent_tools`) ; la carte de chaque agent (Réglages › Agents) en résume le résultat.
3. **Par agent, choisi par l'agent** : `tools.mcp_tools: ["serveur/outil", …]` dans la `config.yaml` du profil. Il ne fait que restreindre le niveau 2 (un outil que l'administrateur ne lui a pas donné reste absent) ; `[]` : aucun outil MCP. WebUI : constructeur d'agent › Serveurs MCP.

Les listes sont lues à la création d'une conversation : une conversation ouverte n'en reçoit pas de nouveaux. Elles sont rejugées à chaque appel : un outil retiré y est refusé aussi. Une liste illisible n'offre rien (jamais « tout »).

## `http_tools` — Outils HTTP d'un profil (`<profil>/config.yaml`)

Clé réservée à la `config.yaml` d'un **profil** (éditeur d'agent, nœud « Outils personnalisés »). Chaque entrée devient un appel nommé que l'outil `http_call` exécute ; seul l'agent qui en déclare reçoit `http_call`.

```yaml
http_tools:
  meteo:
    description: Météo actuelle d'une ville
    method: GET            # GET | POST | DELETE
    url: https://api.exemple.com/v1/meteo?ville={{ville}}
    headers: { Authorization: "Bearer ${METEO_KEY}" }   # secrets : ${NOM}, valeur dans .env
    params: [{ name: ville, description: Nom de la ville, required: true }]
    timeout_s: 20
```

Limites : 16 outils, 8 paramètres, 8 en-têtes ; https seulement, hôte littéral, `{{param}}` jamais dans l'hôte, pas de redirection, adresses privées refusées.
