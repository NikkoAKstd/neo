# Contrat de compatibilité des profils / « bots » (hermes-conduit)

Statut : contrat établi sur les sources upstream (issue #1) ; première implémentation en place (issue #2, § 9).

Sources lues (chemins relatifs aux dépôts) :
- `nousresearch/hermes-agent` @ `0309b005` : `hermes_cli/profiles.py`, `hermes_cli/profile_provision.py`,
  `hermes_cli/web_models.py` (`ProfileCreate`), `hermes_cli/web_routers/profiles.py`.
- `kaishi00/hermes-conduit` @ `2f373d2` : `Conduit/Services/AppState+Profiles.swift`, `AppState+BotMode.swift`, `README.md`.

**Nom montré de l'agent racine.** Son identifiant reste `default` (base, dossiers, sockets, API). Il est montré sous le nom `neo` (`display_name` quand aucun n'est écrit), et `neo` saisi là où un nom de profil est attendu désigne `default`.

## 1. Ce qu'est un « bot »

Un bot est un **profil Neo** (un `NEO_HOME` à part) vu par l'app sous un angle « Bots » : même identifiant,
mais présenté avec un nom d'affichage, un portrait, un modèle, des skills, des outils et des serveurs MCP.
Il n'existe **pas** d'objet « bot » distinct côté serveur : l'app lit `GET /api/profiles` et en tire la liste
(`AppState+Profiles.swift:432-460`, `values = response["profiles"]`, noms en chaîne simple **ou** objets `{name, display_name, …}`).

### Structure sur disque (upstream)

- Profil `default` = la racine `~/.hermes` ; profils nommés = `<racine>/profiles/<id>/` (`profiles.py:291-300`).
- Dossiers créés à chaque profil : `memories sessions skills skins logs plans workspace cron home` (`profiles.py:44`).
- Fichiers : `config.yaml` (modèle, fournisseur, serveurs MCP…), `.env` (secrets), `SOUL.md` (personnalité),
  `profile.yaml` (métadonnées), `memories/MEMORY.md` et `memories/USER.md`, `desktop.json` (apparence, optionnel).
- `profile.yaml` : `description`, `description_auto`, `display_name`, `previous_names[]`, `ui_meta` ; seule la clé
  `ui_meta["neo-bots"]` (dont `title`) est exposée (`profiles.py:875-948`). Les autres clés `ui_meta` restent hors des listes.

## 2. Identifiant

- Regex canonique : `^[a-z0-9][a-z0-9_-]{0,63}$` (`hermes_constants.py:413`) — **64 caractères**, pas 32.
- Normalisation à l'entrée : espaces retirés, minuscules ; `default` insensible à la casse (`profiles.py:370-395`).
  Un type non chaîne est refusé (jamais converti par `str()`, #88842).
- Noms réservés : `neo default test tmp root sudo` (`default` reste valide comme profil racine) ; les noms de
  sous-commandes `neo` ne servent pas d'alias.
- Renommer ajoute l'ancien nom à `previous_names` ; pour `default`, le renommage ne change que `display_name`.
- Message d'erreur type : règle de nommage + suggestion dérivée (`'My Work'` → `my-work`).

## 3. Surface REST utilisée par l'app

| Route (upstream) | Rôle | Corps / réponse essentiels |
|---|---|---|
| `GET /api/profiles` | liste | `{profiles:[{name, path, is_default, model, provider, has_env, skill_count, gateway_running, description, description_auto, display_name, bot_title, ui_meta, distribution_*, has_alias}]}` |
| `POST /api/profiles` | création | `{name, soul?, clone_from?, clone_all, clone_channels, no_skills, description?, provider?, model?, mcp_servers[], keep_skills[], mirror_credentials, share_auth, hub_skills[]}` → `{ok, name, path, model_set, model_error, mcp_written, skills_disabled, hub_installs, soul_set, warnings[]}` |
| `PATCH /api/profiles/{name}` | renommage | `{new_name}` → `{ok, name, path}` (`default` : `{ok, name:"default", display_name, path}`) |
| `DELETE /api/profiles/{name}` | suppression | `{ok, path}` ; ou `{ok, path, identity_settled:false, settlement_pending:true, retry_command}` |
| `GET/PUT /api/profiles/{name}/soul` | SOUL.md | `{content, exists}` / `{content}` → `{ok}` |
| `PUT /api/profiles/{name}/description` | rôle | `{description}` → `{ok, description, description_auto:false}` |
| `PUT /api/profiles/{name}/model` | modèle du profil | `{provider, model}` (les deux requis, sinon 400) → `{ok, provider, model}` |
| `POST /api/profiles/{name}/export`, `POST /api/profiles/import` | archive | voir § 5 |
| `GET/POST /api/profiles/active` | profil actif collant | hors périmètre initial |

Déjà couvert dans `tier1.md` : `GET /api/profiles/sessions`, et le paramètre `profile` des routes sessions, skills,
tools, MCP, cron. La liste (`GET /api/profiles`) et la gestion (POST/PATCH/DELETE/soul/model) ne sont **pas** encore
enregistrées dans le contrat ni implémentées dans neo.

## 4. Comportement actuel de neo

Un seul profil `default` (constante `PROFILE`, `crates/server/src/rest/`) ; autre nom → 404
`Profile '<nom>' does not exist.` Voir `tier1.md` l. 235 et 261.

## 5. Représentation cible dans neo

- **Même disposition disque qu'upstream** : `default` = racine `<home>` ; autres = `<home>/profiles/<id>/` avec
  `config.yaml`, `.env`, `SOUL.md`, `profile.yaml`. Aucune migration pour `default`.
- **Identifiant** : règle du § 2, reprise à l'identique (y compris les noms réservés).
- **Secrets** : toujours hors de `config.yaml` (noms de variables seulement) ; l'export n'inclut jamais `.env`
  ni `auth.json`.
- **Héritage** : champ absent du profil → valeur de la racine.
- **Session** : colonne `profile` (défaut `default`) → sessions existantes rattachées à `default`.
- **Limites de la première version** : pas de `gateway_running`/alias/distribution (valeurs fixes `false`/`null`),
  pas de `hub_skills`, pas de clonage des canaux de messagerie ; `skill_count` calculé paresseusement.

## 6. Import invalide ou non pris en charge

Calqué sur `import_profile` (`profiles.py:2150`) et `refusal()` (`profile_provision.py`) :

| Cas | Comportement |
|---|---|
| Archive absente / illisible | refus (404/400) |
| Plusieurs dossiers racine, ou aucun | refus : « exactement un dossier racine » |
| Nom non déterminable | refus : demander `name` explicite |
| Nom invalide ou réservé | refus avec la règle et une suggestion |
| Import sous `default` | refus (profil racine intégré) |
| Profil déjà existant | refus (409), aucune écriture |
| Chemin sortant de l'archive (`..`, lien absolu) | refus (extraction sûre) |
| Champ inconnu dans `config.yaml` / `profile.yaml` | conservé, ignoré à l'exécution, avertissement |
| Option connue mais non prise en charge (canaux de messagerie, plugins Python, `hub_skills`…) | import accepté, option inactive, `warnings[]` |
| Secret en clair dans les fichiers importés | purgé comme à l'export upstream (`_scrub_export_secrets`) + avertissement |

Erreurs : le texte est expurgé des secrets avant retour (`redact_create_text`). Import **atomique** : extraction dans
un dossier temporaire, validation, puis déplacement ; en cas d'échec, rien n'est créé.

## 7. À trancher / confirmer

- Format d'erreur exact des routes `/api/profiles` côté app (codes 400/404/409 et forme de `detail`) : à relever dans
  les tests Swift (`ConduitTests`) avant de figer.
- Utilité réelle pour l'app de `ui_meta`, `desktop.json` et `previous_names` (rooms, portraits) : à conserver tels
  quels sans les interpréter.
- Faut-il enregistrer `GET /api/profiles` avec `scripts/contract/record.py` contre l'upstream pour obtenir une
  référence exécutable (comme pour les autres routes) ?

## 8. Exemples et tests

Implémentés : `crates/store/src/profile.rs` (identifiants, `profile.yaml`, validation d'import, chemins d'archive sûrs),
exemples dans `tests/contract/profiles/` (`valid-minimal`, `valid-full`, `unknown-field`, `not-a-mapping`, `corrupt`)
et 21 tests dans `crates/store/tests/profile.rs` (bornes 1/64/65 caractères, normalisation, noms réservés, suggestions,
champs inconnus, fichier corrompu, import : racines, nom explicite, `default`, chemins dangereux).

Reste à faire avec #2 : lecture/écriture sur disque, purge des secrets à l'import, contrôle de doublon (409), routes REST.

## 9. Implémentation (issue #2)

**Disposition** (`crates/store/src/profiles.rs`) : `default` = le dossier de données ; les autres profils =
`<données>/profiles/<id>/` avec `config.yaml`, `profile.yaml`, `SOUL.md`. Dossiers en 0700, fichiers en 0600, création
exclusive (échoue si le dossier existe), les liens symboliques ne sont jamais suivis.

**Ce qu'un profil possède aujourd'hui** :
- un identifiant stable (§ 2), un nom d'affichage et une description (`profile.yaml`) ;
- son modèle par défaut : `default_model` dans sa `config.yaml`, un nom de modèle déclaré à la racine
. Si la racine ne le déclare plus, le profil retombe sur le modèle de la racine ;
- sa persona `SOUL.md` (32 Kio au plus), ajoutée à l'invite système de ses sessions sous `# Persona`.

**Sécurité** : seule la clé `default_model` d'une `config.yaml` de profil est lue. Tout autre champ (`server`, `auth`,
`tools`, `mcp`…) est conservé mais ignoré, avec un avertissement : un profil importé ne peut pas élargir un réglage
de sécurité.

**Sessions** : colonne `sessions.profile` (migration 7, défaut `default`) : les sessions existantes appartiennent à
`default`, sans autre changement. Une session garde son profil toute sa vie.

**Interfaces** :

| Interface | Comportement |
|---|---|
| `GET /api/profiles` | `default` puis les profils par nom ; `path` relatif, jamais le chemin de l'hôte |
| `POST /api/profiles` | `{name, soul?, description?, display_name?, model?}` ; options upstream non prises en charge (`clone_*`, `mcp_servers`, `hub_skills`…) acceptées et listées dans `warnings` ; refus = 400 |
| `DELETE /api/profiles/{name}` | 404 inconnu, 400 pour `default` ; supprime le profil **et ses sessions** (suppression permanente, comme « Delete bot » de l'app) ; **409 sans rien supprimer** si une de ses sessions a un tour en cours |
| `session.create {profile}` | modèle et persona du profil ; absent ou `default` = comportement d'avant ; inconnu = erreur `-32602`, aucune session créée |
| `session.list {profile}` | absent ou `all` = tous ; un nom = ce profil ; inconnu = `-32602` |
| `GET /api/profiles/sessions?profile=` | filtre par profil ; `profile_totals` par profil ; chaque ligne porte son profil réel |
| `GET /api/sessions/{id}/messages?profile=` | une session d'un autre profil est un 404 ; `profile` de la réponse = profil réel |
| `PATCH` / `DELETE /api/sessions/{id}` | `profile` accepté s'il existe (404 sinon) |

**Skills : activation par profil** (catalogue partagé, voir `docs/fr/contributing/notes/agent-created.md`, « Activation par profil »).

**Par profil depuis la conception « config par profil »** (`docs/fr/contributing/security/threat-model-profiles.md`) : identifiants `cli_run` (`tools.credentials`), serveurs MCP (`mcp_servers`) et jobs cron (`cron_jobs.profile`). **Pas encore par profil** : les autres outils. Leurs routes ne
connaissent que `default` et `all` (404 pour un profil nommé) : jamais un réglage global appliqué en silence.

**Reste à faire** : renommage, `SOUL.md` / description / modèle modifiables après création, export / import d'archive
(§ 6), providers et modèles propres à un profil, `model.options` par profil, données par profil (skills, MCP, cron).

## 10. RPC `profiles.*` (ce que l'écran « Bots » de l'app appelle)

hermes-conduit n'utilise **pas** les routes REST de création : il appelle des RPC (`HermesClient.swift`). Sans elles,
l'app passe en « gateway non pris en charge » (aucun bot affiché) et ne peut pas créer de bot. Formes reprises de
`tui_gateway/methods_profiles.py` (upstream), implémentées dans `crates/server/src/methods/profiles.rs` :

| Méthode | Paramètres | Résultat |
|---|---|---|
| `profiles.list` | `include_sessions?` (défaut vrai) | `{profiles: [{name, path, is_default, model, provider, description, display_name, skill_count, previous_names, ui_meta_revisions, has_avatar, ui_meta?, last_session, worker_session, canonical_session}], bot_mode_protocol: false, install_id}` |
| `profiles.create` | `name, description?, soul?, provider?+model?, clone_from?, no_skills?, share_auth?, …` | `{ok, name, path, soul_written, model_set, mirrored, warnings}` ; refus : erreur `4061` (nom vide) ou `4062` avec `data: {type, message_parts}` |
| `profiles.describe` | `name` | `{name, description, soul, model: {provider, default}, skills: [{name, enabled}], toolsets: [], toolsets_pinned, mcp_servers: []}` ; `4063` sans nom, `4064` profil inconnu |
| `profiles.configure` | `name` + `ui_meta` (+ `ui_meta_expected_revisions`), `soul`, `description`, `provider`+`model`, `disabled_skills`, … | `{ok, applied: {section: bool, ui_meta_revisions?, ui_meta_conflicts?}}` : sections indépendantes |
| (extension de neo, ignorée par l'app actuelle) `profiles.configure` `permissions` | `{approvals?, tools?}` ou `null` (efface) | `applied.permissions` ; refus : `applied.permissions: false` + `permissions_error` |
| `profiles.get_asset` / `profiles.set_asset` | `name, asset: "avatar", data` (URL de données ou base64) ou `clear` | avatar PNG, JPEG ou WebP, 2 Mo au plus, reconnu à ses premiers octets ; `{found, mime, size, data}` / `{ok, asset, size}` ; codes `4066` à `4070` |

**Correspondances.**
- `provider` + `model` de l'app : le profil retient le **nom du modèle déclaré** dont l'identifiant fournisseur est `model`.
  Un modèle non déclaré ne bloque pas la création : `model_set: false` et un avertissement (l'app le lit ainsi).
  Le `provider` renvoyé est `custom`, comme `model.options`.
- `ui_meta` : fusion par clé (`null` supprime), **comparaison-échange** par clé avec `ui_meta_expected_revisions` (un
  désaccord refuse toute l'écriture et renvoie les révisions actuelles) ; les révisions survivent à la suppression ;
  64 Kio au plus. `ui_meta_revisions` est toujours présent (même vide) : c'est ainsi que l'app détecte la comparaison-échange.
- `disabled_skills` : devient l'activation **propre au profil** des skills (voir `docs/fr/contributing/notes/agent-created.md`).
- `canonical_session` : la conversation du profil titrée exactement `Bot Chat` ; `last_session` : sa dernière conversation non vide.

**Écarts assumés.** `path` est relatif (jamais le chemin de l'hôte). `bot_mode_protocol` est faux : le serveur n'injecte
pas le protocole de messagerie des bots, l'app l'ajoute à `SOUL.md`. Toolsets et serveurs MCP ne sont pas par profil :
listes vides dans `describe`, section `applied: false` dans `configure`. `clone_all`, `clone_channels`, `no_skills`,
`sync_imports` sont acceptés et listés dans `warnings` ; `clone_from` reprend la persona, le modèle et la description de
la source (pas ses secrets). Le modèle du profil `default` est celui de `config.yaml` : l'épingler par `configure` n'est pas appliqué.

**Persona du profil `default`.** Son `SOUL.md` est celui de la racine : absent tant qu'une personne n'en écrit pas un
(l'app le fait par `profiles.configure`), donc l'invite des sessions `default` reste celle d'avant.
