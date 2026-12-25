# Modèle de menace : `neo --server` derrière un SSO

Périmètre : la connexion de la CLI à un serveur placé derrière `oauth2-proxy` (`crates/cli/src/remote/browser.rs`, `remote/server.rs`), les routes que l'administrateur ouvre dans le proxy (`OAUTH2_PROXY_SKIP_AUTH_ROUTES`), et `/auth/native/*` (`crates/server/src/routes_auth.rs`).

## Le parcours

1. La CLI demande `/auth/native/authorize` et reçoit la page de connexion au lieu d'un code : elle sait qu'il y a un SSO.
2. Elle écoute sur `127.0.0.1`, port libre, et ouvre le navigateur sur la même adresse, avec un défi PKCE (S256) et un `state` tirés au sort.
3. Le navigateur passe le SSO. Le proxy pose l'identité ; neo vérifie `auth.allowed_logins` et renvoie un code, à usage unique, vers `127.0.0.1`.
4. La CLI échange le code et son vérificateur contre un jeton d'accès de 12 h, et jette le jeton de renouvellement.
5. Elle ne se sert ensuite que de cinq routes ouvertes, où neo exige ce jeton (ou un ticket qui en vient). `neo mcp serve --server` en demande quatre de plus, en lecture seule et au même jeton ([serveur MCP](threat-model-mcp-server.md)).

## Menaces et parades

| Menace | Parade | Test |
|---|---|---|
| Une requête sans connexion se dit quelqu'un (`X-Forwarded-Email`) sur une route ouverte | `SKIP_AUTH_STRIP_HEADERS=true` retire l'en-tête ; et aucune des cinq routes ne lit l'identité : elles veulent un jeton, un ticket ou un code | `the_sso_header_is_the_identity_and_tailscale_is_ignored`, essai avec le vrai proxy |
| Le client fait passer une autre route pour une route ouverte (`X-Forwarded-Uri`, que le proxy croit avec `REVERSE_PROXY=true`) | La requête arrive sans identité : `/auth/native/authorize` et `/auth/web/session` refusent, les autres veulent un jeton. Le proxy n'est jamais la seule barrière | essai avec le vrai proxy |
| Quelqu'un qui a quitté l'entreprise renouvelle son jeton sans fin | Avec `auth.identity_header`, `/auth/native/refresh` exige l'identité posée par le proxy, donc une session SSO vivante ; la CLI ne garde pas de jeton de renouvellement ; la route n'est pas à ouvrir | `a_token_is_renewed_only_while_the_proxy_vouches_for_the_person`, `behind_a_single_sign_on_the_browser_signs_in_once_and_no_renewal_is_kept` |
| Un autre programme de la machine prend le code au passage | Le code ne vaut rien sans le vérificateur PKCE, qui ne quitte pas la CLI | `pkce_mismatch_is_rejected` |
| Une page web frappe à la porte locale pour imposer son propre code | Seule une réponse qui porte notre `state` (128 bits) compte ; les autres reçoivent 404 et l'attente continue | `behind_a_single_sign_on_…` |
| Le jeton gardé est lu | Fichier `0600`, écrit d'un coup ; laissé hors de `neo backup` ; 12 h au plus | même test |
| Le jeton part vers un autre serveur | Un fichier par adresse, qui doit nommer exactement celle demandée ; `https` hors de cette machine ; aucune redirection suivie | `address`, `kept` |

## Risques acceptés

- **Douze heures** : sur les cinq routes, une personne retirée de l'annuaire garde l'accès jusqu'à la fin de son jeton. SCIM, ou la désactivation dans neo, coupe à l'appel suivant.
- `neo logout` efface le jeton ici ; le serveur n'est pas prévenu et le jeton finit de lui-même.
- Un programme qui tourne sous le compte de la personne lit le fichier, comme il lirait les cookies de son navigateur.
- Le terminal affiche l'adresse de connexion : elle porte le défi et le `state`, pas le vérificateur.
