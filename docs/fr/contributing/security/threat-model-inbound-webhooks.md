# Modèle de menace : webhooks entrants

`POST /api/hooks/{id}` est la seule route de neo qu'un inconnu d'Internet peut avoir à joindre. Elle ne lit aucune identité (ni en-tête de proxy, ni jeton de session) et ne fait qu'une chose : lancer une tâche qu'une personne a écrite, avec un corps que l'appelant a choisi.

Code : `crates/server/src/hook_auth.rs` (secret et preuve), `cron/hooks.rs` (livraisons), `rest/hooks.rs` (routes).

| Menace | Parade | Test |
|---|---|---|
| Appel sans le secret | signature HMAC-SHA256 du corps brut, ou secret en en-tête, comparés en temps constant ; `401` et une ligne d'audit | `a_call_without_a_proof_starts_nothing`, `a_signature_or_the_secret_proves_and_nothing_else_does` |
| Jeton d'une personne rejoué ici, ou secret d'adresse rejoué sur l'API | deux espaces séparés : la route ne connaît que les secrets d'adresse, le reste de l'API ne les connaît pas | `a_call_without_a_proof_starts_nothing` |
| Signature fausse rattrapée par un autre en-tête | une signature présente décide seule | idem |
| Vol de la base ou d'une sauvegarde | la base ne contient aucun secret : il est dérivé de `hooks.key` (0600), exclue des sauvegardes git et de `neo backup` sans `--with-secrets` | `a_secret_is_stable_and_changes_with_the_address_and_the_generation` |
| Secret qui a fuité | renouvellement immédiat à la même adresse (génération suivante) ; fermeture | `a_call_without_a_proof_starts_nothing` |
| Injection de consignes dans le corps | bloc de données entre deux marques portant un nombre aléatoire que l'appelant ignore ; le corps ne peut pas fermer son bloc | `a_body_cannot_close_its_own_block`, `a_signed_call_starts_a_run_that_receives_the_body_as_data` |
| Action sensible obtenue par injection | `cron_mode: approve` et `smart` deviennent `card` pour cette exécution ; la session compte comme ayant lu un contenu non fiable (`security.taint`) | `what_a_call_leads_to_is_never_approved_without_a_person`, `a_webhook_delivery_taints_the_run` |
| Rejeu | livraison reconnue à son identifiant (`X-GitHub-Delivery`…) parmi les 200 dernières | `a_delivery_is_kept_once_taken_once_and_its_body_is_then_erased` |
| Déluge d'appels, corps énorme | 1 Mo au plus, débit par adresse, 20 livraisons en attente, 10 par exécution, une exécution planifiée à la fois | `bodies_and_rates_are_bounded_and_the_switch_closes_every_address`, `a_run_never_receives_more_than_its_share` |
| Tâche en pause réveillée de l'extérieur | `409`, la tâche reste en pause | `a_call_without_a_proof_starts_nothing` |
| L'agent ouvre une adresse pour être joint | aucun outil ne le fait ; `cron.hooks` est au plancher de l'outil `config` ; un opérateur n'en ouvre pas non plus | `only_an_administrator_opens_an_address` |
| Secret dans un journal | jamais accepté dans l'adresse ; le journal ne note ni en-tête ni corps | `access_log` |

## Ce qui reste

- L'identifiant de livraison n'est pas signé : qui a capté un appel complet peut le rejouer en changeant l'identifiant. HTTPS est la parade ; ne donnez pas à une tâche déclenchée de l'extérieur une action qu'on ne veut pas voir répétée.
- Le secret envoyé tel quel en en-tête est lisible par chaque proxy traversé. Préférez la signature.
- Le modèle peut encore se laisser influencer par le corps dans ce qu'il **écrit** (son compte rendu). Lisez-le comme tel.
- Exposer `/api/hooks/` demande un proxy. S'il publie davantage que ce chemin, il publie neo : l'identité y repose sur un en-tête.
