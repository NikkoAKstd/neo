# Web, navigateur et écran

La recherche et les pages web, le navigateur de l'agent, son écran. [Toutes les sections](../config.md).

## `web` — Outils web

Il n'y a pas d'interrupteur général :

- `web_search` est offert dès qu'un fournisseur est utilisable, avec ou sans le démon d'outils : c'est le serveur qui fait la requête ;
- `web_fetch` est toujours offert aussi. Ce qu'il vous demande dépend de l'endroit où neo tourne :

| | Qui lit la page | Votre accord |
|---|---|---|
| **Avec le démon d'outils** (`tools.enabled: true`) | le démon, isolé | aucun |
| **Sans lui** (Mac, éditeur, serveur ou cluster dont les outils sont coupés) | neo lui-même | une carte par site |

Partout, seules les adresses publiques sont joignables, redirections comprises. Sans le démon, rien n'isole l'agent et une adresse peut faire sortir des données, donc :

- la carte montre l'adresse entière **avant que quoi que ce soit ne parte**. *Pour la session* couvre les autres pages du même site ; un sous-domaine est un autre site ;
- une page qui redirige vers un autre site n'est pas suivie : ce site a sa propre carte ;
- pour ne plus être interrogé, mettez les sites de confiance dans `web.policy.allow` (l'agent ne lit alors **que** ceux-là), ou ajoutez `web_fetch:docs.example.com` à `tools.allow.always`. Faites l'un ou l'autre pour une tâche planifiée : sa carte expire si personne ne répond.

Si `tools.enabled` vaut `true` et que le démon est injoignable, aucun des deux outils n'est offert jusqu'à son retour.

`policy.allow` et `policy.deny` s'appliquent aux deux.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `search.provider` | `String` | `"tavily"` | Fournisseur de `web_search` : `tavily`, `brave`, `exa`, `searxng` ou `duckduckgo`. Sans fournisseur utilisable (clé absente), l'outil n'est pas proposé |
| `search.api_key_env` | `String` | `"TAVILY_API_KEY"` | Nom de la variable de la clé Tavily |
| `search.key_env` | `Map` | `{}` | Nom de la variable d'un autre fournisseur (défauts : `BRAVE_SEARCH_API_KEY`, `EXA_API_KEY`) |
| `search.fallbacks` | `[String]` | `[]` | Fournisseurs essayés ensuite si le premier échoue (5 au plus en tout) |
| `extract.enabled` | `bool` | `false` | Offre `web_extract` : le texte lisible de plusieurs pages |
| `policy.deny`, `policy.allow` | `[String]` | `[]` | Sites interdits, ou seuls sites permis (sous-domaines compris) |
| `browser.enabled` | `bool` | `false` | Offre l'outil `browser` : un vrai navigateur pour l'agent (ci-dessous) |
| `browser.max_chars` | `usize` | `20000` | Caractères du texte d'une page rendus par action (2000..40000) ; l'agent peut demander la suite |
| `browser.idle_s` | `u64` | `600` | Secondes sans action avant la fermeture du navigateur d'une conversation (60..3600) |

### `web.browser` — Un navigateur pour l'agent

Avec `web.browser.enabled: true`, l'agent peut **ouvrir une page, la lire, cliquer, écrire, choisir dans une liste, appuyer sur une touche, défiler, revenir en arrière et la capturer**. Le JavaScript de la page s'exécute : c'est l'outil des sites que `web_fetch` ne sait pas lire.

- **Ce qui demande votre accord** : cliquer, écrire, choisir, appuyer sur une touche. La carte nomme le site et l'élément tels que le navigateur les voit (jamais comme le modèle les raconte), et l'action est refusée si la page a changé entre-temps. « Pour cette session » vaut pour **un site**. Répondre « OK » à une question de la page (« Supprimer ? ») se demande à part ; sans cela, la réponse est « Annuler ». Ouvrir, lire, défiler et capturer ne demandent rien, comme `web_fetch`.
- **Où il tourne** : dans le démon d'outils, jamais dans le serveur. Chromium garde son propre bac à sable, dans son cgroup et dans un espace de noms réseau **vide** dont la seule sortie est le proxy filtrant : adresses publiques en 80 et 443 seulement, pour la page comme pour ses images, ses scripts et ses redirections. `web.policy` et `tools.network` s'appliquent (`deny` : pas de navigateur ; `allowlist` : ses hôtes seulement).
- **Ce qu'il n'a pas** : vos comptes, vos cookies, vos mots de passe. Le profil est créé vide pour chaque conversation et effacé avec elle ou après `idle_s`. Ni téléchargement, ni envoi de fichier, ni extension.
- **Les captures** sont rangées dans l'espace de travail (`browser/`) et publiées comme artefacts : vous les voyez dans la conversation. Le modèle les regarde avec `vision_analyze`, si un modèle de vision est réglé.
- **Limites** : 1 Gio et 2 navigateurs ouverts à la fois par démon ; un cadre servi par un autre site n'est pas lu ; les sites qui bloquent les robots le bloquent aussi (il ne se déguise pas). Les commandes de l'agent tournent sous le même compte système que le navigateur : une commande que vous approuvez pourrait lire son profil tant qu'il est ouvert.

**Installation** (Linux, démon systemd) :

```bash
sudo apt install chromium
sudo install -D -m 0644 deploy/neo-tools.service.d/browser.conf.example /etc/systemd/system/neo-tools.service.d/browser.conf
sudo systemctl daemon-reload && sudo systemctl restart neo-tools
```

Le drop-in autorise les espaces de noms qu'il faut à l'isolement et relève la mémoire du démon (Chromium ne tient pas dans les 400 Mo de l'unité). Puis `web.browser.enabled: true`, redémarrage du serveur, et le **diagnostic** des réglages dit si le navigateur démarre. Un Chromium installé ailleurs se donne au démon par `--browser CHEMIN`. L'image Docker et le déploiement Kubernetes n'embarquent pas Chromium.

## `computer` — Écran, souris et clavier

L'outil `computer` : l'agent regarde un écran et s'en sert comme une personne. Le guide est dans [computer-use.md](../computer-use.md). Réservé à l'humain (l'outil `config` de l'agent ne peut pas changer cette section).

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `desktop.enabled` | `bool` | `false` | Un **bureau isolé** par conversation, sur la machine du démon d'outils |
| `desktop.size` | `String` | `"1280x800"` | Taille de cet écran : `1280x800`, `1024x768`, `1280x1024` ou `1440x900` |
| `desktop.idle_s` | `u64` | `900` | Secondes sans action de l'agent avant la fermeture du bureau (60..7200) |
| `share.enabled` | `bool` | `false` | Accepte qu'une personne prête **son propre ordinateur** à ses conversations (`neo computer share`) |
