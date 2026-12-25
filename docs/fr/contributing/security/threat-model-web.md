# Modèle de menace : interface web

Périmètre : `GET /` et les fichiers de `web/out` (`crates/server/src/web.rs`), `POST /auth/web/session` (`crates/server/src/routes_auth.rs`), et la page elle-même (`web/`). Le reste (WebSocket, REST, outils) est inchangé : voir [`docs/fr/contributing/security/threat-model-tools.md`](threat-model-tools.md) et `crates/server/src/auth/identity.rs`.

## Ce qui est protégé

L'accès à la conversation, donc indirectement aux outils de l'assistant (fichiers, shell, web) et à la mémoire.

## Chaîne de confiance

Navigateur → `tailscale serve` (HTTPS du tailnet, identité injectée) → serveur en loopback. La page est publique pour qui joint le port : elle ne contient aucun secret. L'accès se joue à `POST /auth/web/session` : il faut une requête de pair **loopback**, **sans** `Tailscale-Funnel-Request`, avec **un** `Tailscale-User-Login` présent dans `auth.allowed_logins` (mêmes règles que `/auth/native/authorize`, `identity.rs`), puis un jeton d'accès valable 12 h ; le login est revérifié à chaque appel d'API.

## Menaces et parades

| Menace | Parade | Test |
|---|---|---|
| Une page d'un autre site (CSRF) fait appeler `/auth/web/session` par le navigateur de la victime pour lire un jeton | L'en-tête `X-Neo-Web: 1` est obligatoire : hors liste sûre de CORS, il impose une requête préalable (preflight) que le serveur ne satisfait jamais (aucun `Access-Control-Allow-*`). Si le navigateur indique `Sec-Fetch-Site`, il doit valoir `same-origin`. La réponse n'est lisible que de la même origine. | `web_session_refuses_what_a_cross_site_page_could_send` |
| Détournement de WebSocket (CSWSH) | Le ticket (usage unique, 30 s) exige un jeton, que seule la même origine obtient. Il voyage dans le sous-protocole, pas dans l'URL. | `ws_subprotocol.rs` (existant) |
| Identité forgée depuis une machine du tailnet ou Internet | Pair non loopback refusé ; Funnel refusé ; une valeur, ASCII imprimable, dans la liste (insensible à la casse, sans rognage). | `web_session_needs_an_allowed_tailscale_identity_from_loopback` |
| Vol du jeton dans le navigateur | Jeton en mémoire de l'onglet seulement (ni `localStorage`, ni cookie) ; pas de jeton de rafraîchissement ; aucune donnée utilisateur ne devient du HTML (Markdown sans HTML brut) ; CSP `default-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'`, `base-uri 'none'`. Réserve : `script-src` garde `'unsafe-inline'`, l'export statique de Next en a besoin pour son amorçage ; la barrière contre une injection est donc l'absence de HTML brut, pas la CSP. | CSP : `pages_are_served_with_security_headers…` |
| Clickjacking | `X-Frame-Options: DENY` et `frame-ancestors 'none'`. | idem |
| Lecture de fichiers du serveur par chemin (`/../neo.db`, `/.env`, lien symbolique) | Chemin décodé puis refusé s'il contient `..`, `\`, NUL ou un segment caché ; le fichier résolu (liens suivis) doit rester sous la racine canonique ; 8 Mio au plus ; seulement `GET` et `HEAD`. | `web::tests::traversal_and_hidden_files_are_refused`, `a_symlink_out_of_the_root_is_refused` |
| La page masque l'API | Les chemins `/api/…` et `/auth/…` ne sont jamais servis comme pages (404 JSON habituel). | `pages_are_served_with_security_headers_and_the_api_keeps_its_404` |
| Les copies de lecture hors connexion révèlent des conversations à qui ouvre l'appareil | Éteint par défaut, activé appareil par appareil par la personne, avec l'avertissement à côté du réglage. Texte seul, secrets connus masqués, 20 conversations. Éteindre efface copies et cache ; un refus 403 du serveur aussi. `GET /api/offline` suit le cloisonnement de la liste des conversations. | `search_everywhere.rs`, `offline.test.ts` |
| Le service worker sert une vieille réponse de l'API, ou s'interpose partout | Il n'intercepte rien sans `?offline=1`. Avec, seulement les pages (réseau d'abord) et les fichiers à empreinte ; jamais `/api/`, `/auth/`, une autre origine ni un envoi. | `sw.test.ts` |
| La recherche partout montre ce qu'on n'a pas le droit d'ouvrir | Conversations et artefacts filtrés par propriétaire dans la requête SQL. Tâches, mémoire et documents de projets suivent la règle de leur page : communs aux personnes du serveur. | `search_everywhere.rs` |
| Mode CLI pris pour un shell | Aucun terminal ni processus n'est ouvert : le mode CLI ne fait que des appels RPC de la WebApp. Une commande `shell_exec` de l'assistant passe toujours par le démon isolé et sa carte d'approbation. | — |

## Risques acceptés

- Un autre utilisateur du VPS qui joint `127.0.0.1:9119` forge l'en-tête d'identité (même risque résiduel que pour l'app, `identity.rs` : VPS mono-utilisateur).
- Chaque ouverture de la page émet un jeton (et sa ligne de rafraîchissement, 30 jours, jamais communiquée) ; la purge périodique existante les retire. Pas de limite de débit propre à cette route : la liste d'autorisation et le tailnet font la barrière.
- Les dépendances npm (Next, React, react-markdown) s'ajoutent à la chaîne de construction, pas à l'exécution sur le VPS (fichiers statiques).
- Pas d'invalidation à la déconnexion : fermer l'onglet suffit, le jeton n'existe qu'en mémoire.
- Les copies de lecture hors connexion ne sont pas chiffrées par Neo : elles valent ce que vaut le verrouillage de l'appareil.
