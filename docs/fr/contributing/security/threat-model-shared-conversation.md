# Modèle de menace : conversation partagée

`GET /api/shares/{id}` rend une conversation à quelqu'un qui n'a pas de compte. C'est, avec les webhooks entrants, la seule route de données sans identité. Elle ne montre qu'une copie, faite et masquée à l'avance ; elle ne lit jamais la conversation elle-même.

Code : `crates/server/src/rest/shares.rs` (routes), `crates/store/src/shares.rs` (copies), `hook_auth.rs` (secret), `web/src/components/SharedPage.tsx` (page).

| Menace | Parade | Test |
|---|---|---|
| Lire sans le lien | secret HMAC-SHA256 de 256 bits, dérivé de `hooks.key`, comparé en temps constant ; un mauvais secret, un lien fini et un lien inconnu donnent la même réponse `404` | `a_link_shows_a_masked_copy_until_it_is_removed` |
| Secret dans un journal ou un en-tête `Referer` | il suit le `#` de l'adresse, que le navigateur n'envoie pas ; la page le met dans un en-tête ; `Referrer-Policy: no-referrer` | `shares.test.ts`, `access_log` |
| Le secret du lien ouvre autre chose, ou un jeton de personne ouvre le lien | deux espaces séparés | `a_link_shows_a_masked_copy_until_it_is_removed` |
| Fuite de secrets, de fichiers, de résultats d'outils | seuls les messages de la personne et les réponses sont copiés, après le masquage complet (coffre et formes connues) ; ni outils, ni raisonnement, ni messages cachés, ni login, ni identifiant de session | idem |
| Lien oublié | durée obligatoire, bornée par `interface.share_days` ; la copie est effacée avec les jetons expirés, avec le lien et avec la conversation | `a_link_ends_with_its_date_with_its_conversation_and_when_links_are_turned_off` |
| Un lecteur, ou une autre personne en mode entreprise, partage la conversation | mêmes règles que toute écriture sur `/api/sessions/{id}/…` : rôle, puis propriétaire ; chaque lien créé ou supprimé entre au journal d'audit | `roles_layer` |
| L'agent publie la conversation | aucun outil ne crée de lien | — |
| Vol de la base | elle contient les copies masquées, pas les secrets des liens | — |

## Ce qui reste

- Le masquage reconnaît des formes. Une information confidentielle sans forme de secret passe : la personne relit avant d'envoyer.
- Qui reçoit le lien peut le transmettre, et garder ce qu'il a lu.
- La portée est celle du serveur : un proxy qui publie `/api/shares/` et `/share/` sur Internet y publie aussi les liens.
