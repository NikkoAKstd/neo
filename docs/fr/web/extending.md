# Plugins, mods et développement

Ajouter à l'interface : la marketplace, les mods, ou son code. [Toutes les pages sur l'interface](../web.md).

## Marketplace de plugins

Réglages › **Plugins** › *Marketplace* : on parcourt un catalogue (recherche, niveau de confiance, catégorie) et on installe un plugin en un clic. Un plugin installé arrive **toujours désactivé** ; on l'active ensuite dans la liste au-dessus.

| Source | Format | Confiance |
|---|---|---|
| **Hermes Agent** (intégrée) | `plugin-catalog/*.yaml` de `NousResearch/hermes-agent`, avec un commit épinglé | selon l'entrée (officiel, vérifié, communauté) |
| **Claude Code** (intégrée) | `.claude-plugin/marketplace.json` de `anthropics/claude-plugins-official` | vérifié |
| **Vos sources** (8 au plus) | un `marketplace.json` à une adresse `https://…`, ou un dépôt GitHub | **non vérifiée** : chaque installation demande une confirmation |

![Marketplace sur téléphone](../../assets/screenshots/web/settings-plugins-mobile.png)

- **L'installation est fermée par défaut** : `plugins.install.enabled: true` dans `config.yaml`, puis redémarrage. On peut parcourir sans elle.
- **Analyse statique** : un plugin classé `dangerous` est refusé ; `caution` montre les constats (sévérité, fichier et ligne) et laisse choisir « Installer quand même (désactivé) ». Un texte qui ne fait que *décrire* une commande, dans une doc ou des tests, ne bloque pas.
- Les **serveurs MCP** d'un plugin ne démarrent qu'à son activation et gardent l'approbation par appel.
- Un plugin **Claude Code** n'est pas forcément compatible : ses skills sont repris, pas ses hooks, commandes ni agents. Un plugin qui demande une version plus récente du serveur est grisé avec la raison.
- Il faut `git` et l'accès à `github.com` depuis le serveur ; seul `https://` est accepté.

<details>
<summary>En détail : formats, analyse, API</summary>

- **Hermes Agent** : chaque entrée donne `repo`, `subdir`, `sha` épinglé, `tier` et `requires_neo`. Le catalogue se lit dans un clone partiel gardé en cache une heure (`<données>/cache/marketplaces/`).
- **Claude Code** : sources `github`, `url`, `git-subdir` et chemins relatifs ; `command`, `npm`… ne sont pas pris en charge.
- **Vos sources** : format Claude Code, ou dossier `plugin-catalog/` au format Neo ; stockées dans `<données>/plugins/marketplaces.json`.
- **L'installeur** est celui de `neo plugins install` : clone borné, commit exact quand l'entrée en donne un, refus d'écraser ; ni `ssh`, ni `file`, ni `http`.
- **Ce que l'analyse ignore** : hors `skills/`, une commande `rm -rf ~/…`, une modification de config d'agent ou une lecture de variables d'environnement citée dans un fichier `.md`/`.txt`/`.rst` ; sous `docs/` et `tests/`, des jetons factices et des lectures d'environnement. Tout le reste bloque, y compris le même texte dans un skill ou un script (`tests/run.sh`), et toute exfiltration, téléchargement lancé ou injection d'instructions où qu'ils soient.
- **`caution`** (par exemple un skill qui cite `printenv`) : l'installation répond `409` avec les constats, puis accepte `accept_caution: true`. En CLI : `neo plugins install --force`.
- **Plugin Claude Code sans `plugin.yaml`** : s'il a un dossier `skills/`, l'installation en écrit un qui déclare ces skills (nom, version et description lus dans `.claude-plugin/plugin.json`) et le dit. Sans `skills/`, il s'installe mais ne peut pas être activé.
- Les serveurs MCP d'un plugin viennent de `mcp.json` ou `mcp_servers`. Les *connectors* hébergés du portail Nous (OAuth) ne sont pas pris en charge.
- API : `GET|POST /api/dashboard/marketplaces`, `DELETE …/{id}`, `GET …/{id}/plugins`, `POST …/{id}/install` (`name`, `confirm_unverified`, `accept_caution`).

</details>

## Mods d'interface

Un **mod** est un plugin dont `plugin.yaml` porte une section `mod:` ; il s'installe et s'active comme les autres. Ses trois parties de base sont **déclaratives** : trois fichiers JSON, **aucun code tiers**.

```yaml
# plugin.yaml
name: nuit-bleue
version: 1.0.0
description: Thème bleu nuit
mod:
  theme: theme.json      # jetons de couleur
  status: status.json    # ligne d'état
  toasts: toasts.json    # notifications
```

| Fichier | Contenu | Validé par le serveur |
|---|---|---|
| `theme.json` | `{"dark": {"accent": "#33ccff", "bg": "oklch(0.17 0.03 255)"}, "light": {…}}` | jetons de la liste `bg, panel, panel-2, raised, field, line, line-strong, text, muted, faint, accent, accent-ink, accent-text` ; valeurs `#hex`, `oklch()`, `oklab()`, `rgb()`, `hsl()` **sans fonction imbriquée** (`url()`, `var()`, `calc()` refusés). Pas `danger`, `ok`, `warn` : les couleurs d'alerte et d'approbation ne se redéfinissent pas |
| `status.json` | `{"template": "{model} · {context_pct}%"}` | champs `model, profile, project, context_pct, tokens_in, tokens_out, calls, state` ; 120 caractères ; du **texte** (aucun HTML) ; affiché sous la recherche du rail |
| `toasts.json` | `{"rules": [{"on": "turn_end", "min_seconds": 60, "message": "Terminé"}]}` | événements `turn_end` (avec `min_seconds`), `connection_lost`, `connection_restored` ; 8 règles, message de 100 caractères en texte brut |

- **Mode sûr** : ajoutez `?safe=1` à l'adresse et plus aucun mod ne s'applique, le temps de l'onglet ; `?safe=0` les rend. Désactiver le plugin (Réglages › Plugins, ou `plugins.disabled` dans `config.yaml`) les retire pour de bon.
- **Essayer avant d'activer** : « Essayer 30 s » applique son thème et sa ligne d'état, puis « Garder (activer) » ou « Annuler ». Ses toasts ne sonnent pas pendant l'essai.
- Plusieurs mods : le dernier thème l'emporte, jeton par jeton. L'accent teinte seul ses dérivés (survol, anneau de focus). La CLI ignore les mods.

![Mod d'interface : thème et ligne d'état](../../assets/screenshots/web/mod-theme.png)

![Aperçu d'un mod avant activation](../../assets/screenshots/web/mod-preview.png)

Le serveur ne sert (`GET /api/dashboard/mods`) que les mods des plugins **actifs** ; l'aperçu passe par `GET /api/dashboard/agent-plugins/{nom}/mod`. Une partie invalide est écartée avec sa raison (`problems`) sans retirer les autres. Un chemin qui sort du dossier, un lien symbolique ou une clé inconnue invalide le manifeste. Un mod installé porte une pastille « mod » ; la marketplace n'a pas de filtre « Mods », car les catalogues n'indiquent pas encore lesquels en sont.

### Panneaux isolés

Un mod peut apporter des **panneaux** : une page HTML **autonome** (≤ 256 Kio, un seul fichier) affichée dans un dock à droite du chat. C'est le seul endroit où du code tiers tourne dans le navigateur, d'où un cadre strict.

```yaml
mod:
  panels:
    - id: session
      title: Session
      entry: panels/session.html
      data: [session, theme]     # sources en lecture seule, parmi celles-ci
```

![Panneau de mod à droite du chat](../../assets/screenshots/web/mod-panel.png)

- **Consentement dédié** : un panneau n'est servi que si le plugin est **actif** et que vous avez cliqué « Autoriser l'exécution » (Réglages › Plugins, avec l'avertissement « ce mod exécute du code dans votre navigateur »). Le consentement est lié à l'empreinte du dossier : un plugin modifié après coup la perd.
- **Page vérifiée** par le serveur (`GET …/agent-plugins/{nom}/mod/panels/{id}`) : fichier ordinaire (pas de lien symbolique), UTF-8, sans adresse externe, `<script src>`, `<link>`, `<iframe>`, `<object>`, `<embed>`, `<base>`, `<form>`, `@import` ni `http-equiv`.
- **Cadre isolé** : `<iframe sandbox="allow-scripts">` **sans** `allow-same-origin` (origine opaque : ni cookies, ni stockage de l'app, ni jeton), CSP `default-src 'none'; connect-src 'none'; img-src data:` posée avant le contenu, `referrerpolicy=no-referrer`.
- **Canal `postMessage`** : le panneau envoie `{type: "neo:request", id, source}` (réponse `neo:response`) ou `{type: "neo:subscribe", source}` (mises à jour `neo:update`). Le shell ne répond que pour les sources **déclarées** dans le manifeste ; elles se limitent à `session` (modèle, agent, projet, état, % de contexte, jetons, appels) et `theme` (variante et jetons de couleur courants), lues dans le navigateur. Aucune écriture, aucun tour lancé, aucune donnée du serveur de plus.
- `?safe=1` les retire avec le reste des mods.

### Hooks proposés

Un mod peut **proposer** des hooks ; ils n'entrent dans la configuration qu'après un clic « Ajouter ce hook » (Réglages › Plugins), qui montre la commande.

```yaml
mod:
  hooks:
    - event: turn_end            # pre_tool_call, post_tool_call, turn_end, session_start, session_end, post_compact
      command: echo fini >> ~/.neo/tours.log
```

![Fiche d'un mod : panneau et hook proposés](../../assets/screenshots/web/mod-hooks.png)

- La commande est une ligne de shell (≤ 1024 caractères) ; `pre_llm_call` et la modification des appels ne sont pas proposables. `tools`, `matcher` et `timeout_s` sont facultatifs.
- Le hook retenu est stocké dans `plugins/mod-hooks.json` (pas dans `config.yaml`), lié à l'empreinte du plugin, avec le texte **du manifeste** (jamais celui d'une requête). Il n'est fusionné aux `hooks.*` qu'au **démarrage** du serveur, pour un plugin actif et inchangé, dans la limite d'événements de `hooks.*`. Il s'exécute dans le démon d'outils : `tools.enabled` est requis, comme pour tout hook.
- « Retirer ce hook » l'enlève au prochain démarrage ; désactiver ou modifier le plugin l'écarte aussi.

## Développement de l'interface

```bash
cd web
npm ci
npm test                    # vitest : état de la conversation
npm run typecheck
npm run build               # export statique dans web/out
```

Un texte visible s'écrit en français dans `tr("…")` (`web/src/lib/i18n.ts`) et sa traduction va dans `web/src/lib/i18n.en.ts` ; un texte sans traduction reste en français. `node web/scripts/i18n-wrap.cjs --dry` signale les textes oubliés.

`npm run build` (`web/scripts/build.mjs`) pré-rend l'interface deux fois, en français (`out/`) et en anglais (`out/_en/`, mêmes scripts) : React n'a rien à refaire au chargement. `npm run build -- --fr-only` ne fait que le français, plus vite.

Itérer avec le rechargement à chaud (`npm run dev`, http://localhost:3000) contre un vrai serveur du tailnet :

```bash
NEO_DEV_TARGET=https://vps.tailnet.ts.net \
NEXT_PUBLIC_NEO_WS_ORIGIN=wss://vps.tailnet.ts.net \
npm run dev
```

`/api` et `/auth` sont relayés vers le serveur ; le WebSocket, que les `rewrites` de Next ne relaient pas, le joint directement. Il faut être sur le tailnet, et que le relais n'ajoute pas d'identité : `/auth/web/session` exige que la page vienne de la même origine (`Sec-Fetch-Site: same-origin`). Préférez construire (`npm run build`) et laisser le serveur servir `web/out`.

**Accessibilité.** `scripts/screenshots/audit.mjs` parcourt les pages, les onglets de Réglages et quelques états en 390 px et en 1280 px. Il signale, et sort en erreur s'il trouve quelque chose :

- les débordements horizontaux, les cibles de moins de 24 px, les blocs dont le texte touche le bord ;
- les textes d'interface de plus de 80 caractères affichés d'office (l'explication va derrière un bouton « i ») ;
- les violations axe-core (WCAG 2.1 AA).

**Protocole** ([contrat](../contributing/contract/tier1.md)) : `POST /auth/web/session` → jeton ; `POST /api/auth/ws-ticket` → ticket ; WebSocket `/api/ws` (ticket dans le sous-protocole `neo-gateway-ticket.<ticket>`) ; RPC `session.create|resume|title|interrupt`, `prompt.submit`, `approval.respond`, `clarify.lock`, `config.set`, `model.options`, `commands.catalog` ; REST `GET /api/profiles/sessions`, `PATCH|DELETE /api/sessions/{id}`.
