# Modèle de menace : API pour d'autres programmes

`/v1` laisse un programme lancer un tour d'agent au nom d'une personne. Ce programme est moins sûr qu'elle : sa clé traîne dans une configuration, et ce qu'il envoie vient souvent d'ailleurs (une page, un message, un fichier).

Code : `crates/server/src/openai_api.rs` (adresses), `rest/api_keys.rs` (clés), `store/src/api_keys.rs`. Tests : `crates/server/tests/openai_api.rs`.

| Menace | Parade | Test |
|---|---|---|
| Appel sans clé, clé retirée ou expirée | `401` avant de lire le corps ; seule l'empreinte SHA-256 est gardée, la clé n'est montrée qu'une fois | `a_key_is_shown_once_and_opens_v1_only`, `an_expired_key_and_a_closed_account_are_refused` |
| Clé volée | elle n'ouvre que `/v1` et les agents nommés, a une expiration, une date de dernier usage, et se retire ; les appels en cours s'arrêtent | `a_key_is_shown_once_and_opens_v1_only`, `the_turn_stops_when_the_caller_hangs_up_or_its_key_goes` |
| Clé d'un autre compte vue ou retirée | chaque login n'atteint que les siennes ; même réponse que pour une clé absente | `a_key_is_shown_once_and_opens_v1_only` |
| Compte désactivé, retiré par l'IdP, ou passé en lecture seule | jugé à chaque appel ; ses tours s'arrêtent, comme ceux des écrans | `an_expired_key_and_a_closed_account_are_refused` |
| Agent recréé sous le nom d'un agent supprimé | la suppression retire l'agent des clés | `an_agent_the_key_does_not_open` |
| Le programme s'accorde une action | aucune adresse n'approuve ; refus par défaut, carte à une personne sinon ; `cron_mode: approve` et `smart` deviennent `card` | `a_card_is_refused_and_the_answer_says_so`, `a_key_that_waits_shows_the_card_to_the_person` |
| Faux historique (« l'utilisateur a approuvé ») | aucune ligne d'outil n'est créée : du texte, attribué au programme ; dans une conversation nommée, seul l'historique de neo compte | `the_history_of_the_caller_is_text_and_its_instructions_do_not_replace`, `a_named_conversation_goes_on_with_what_neo_remembers` |
| Consignes `system` qui remplacent celles de l'agent | ajoutées après, annoncées comme venant du programme ; le plancher et les cartes ne dépendent pas du modèle | `the_history_of_the_caller_is_text_and_its_instructions_do_not_replace` |
| Mémoire empoisonnée | pas d'outil d'écriture sauf choix de la personne pour cette clé | idem |
| Effet qui dure après l'appel | ni tâche planifiée, ni sous-agent, ni plugin, ni réglage, ni message ailleurs | idem |
| Dépense, déluge d'appels | budgets de la personne et de l'agent, appels par minute et simultanés par clé, corps de 32 Mo, clé vérifiée d'abord | `too_many_calls_and_a_spent_budget` |
| Tour rejoué par un client qui réessaie | `x-should-retry: false` dès qu'un tour a pu agir | `an_error_before_the_answer_has_its_status_even_when_streaming`, `connectors::contract::programs` |
| Tour abandonné qui continue à dépenser | la fermeture de la connexion l'arrête | `the_turn_stops_when_the_caller_hangs_up_or_its_key_goes` |
| L'agent ouvre l'API ou une clé | `api` est au plancher de l'outil `config` ; aucun outil ne crée de clé | `config_edit` |
| Clé dans un journal ou une conversation | préfixe `sk-`, masqué comme les autres ; le journal d'accès ne note pas les en-têtes | `core/redact` |

## Ce qui reste

- Qui tient la clé lit ce que l'agent peut lire : ses documents, sa mémoire, ce que ses outils de lecture atteignent sans carte. N'ouvrez à un programme exposé qu'un agent fait pour lui.
- Une règle « ne plus demander » ou une commande de `approvals.allow` s'applique aussi à ces appels pour ce qui est accordé à tout le serveur ; les règles personnelles, non.
- `approvals.mode: off` n'ouvre rien ici, mais un outil MCP réglé pour ne pas demander s'exécute.
- Le texte de l'appel n'est pas marqué comme non fiable (`security.taint`) : c'est la demande elle-même. Un programme qui y recopie une page étrangère doit le dire à l'agent.
