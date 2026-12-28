# Modèle de menace : recherche par le sens

`semantic` envoie le texte des documents à un modèle d'embeddings et garde des vecteurs dans la base. Deux choses changent : du texte peut quitter la machine sans que l'agent l'ait demandé, et une trace des documents vit hors de leurs dossiers.

Code : `crates/server/src/semantic.rs` (index, classement), `store/src/semantic.rs` (tables), `crates/tools/src/daemon/library.rs` (passages, fusion). Tests : `crates/server/tests/semantic.rs`.

| Menace | Parade | Test |
|---|---|---|
| Texte envoyé à une machine que personne n'a choisie | tout hôte autre que `localhost` ou une adresse de boucle locale doit être recopié dans `semantic.send_to` ; aucune redirection suivie ; un modèle local est appelé sans le proxy de l'environnement | `nothing_leaves_for_a_machine_that_was_not_named`, `a_local_model_is_not_called_through_the_proxy` |
| L'agent allume l'option, ou change de fournisseur | `semantic` et les adresses des fournisseurs sont au plancher de l'outil `config` | `config_edit` |
| Secret envoyé avec un document ou une question | valeurs connues et formes de secrets masquées avant l'envoi | `known_secrets_do_not_leave` |
| Document d'un autre trouvé par le sens | le démon liste ce que la session peut lire à cet instant ; seuls ces vecteurs sont lus et classés | `a_search_sees_only_what_its_session_may_read` |
| L'index lit plus que la session | il passe par la session qui a cherché, avec les dossiers de la machine qui lui étaient accordés | idem |
| Le modèle forge les arguments internes (`index`, `near`) | retirés de tout appel du modèle | `tools/execute_code_tool::a_model_cannot_ask_for_the_index_of_the_documents` |
| Trace d'un document supprimé | passage toutes les dix minutes : ce qu'aucune liste ne montre plus est effacé ; option éteinte, tout est effacé au démarrage | `what_changes_is_followed_and_what_goes_leaves_nothing` |
| Réponse piégée du modèle : trop grosse, incomplète, illisible | taille bornée, nombre et longueur des vecteurs vérifiés ; seul le code HTTP d'une erreur est montré | `words_answer_when_the_model_does_not` |
| Dépense sans fin | plafond de jetons par jour, pause, dépense inscrite au registre | `it_stops_at_its_budget_and_when_paused` |

## Ce qui reste

- Un vecteur laisse deviner de quoi parle un passage. Qui lit la base en lit déjà les conversations ; l'index a la même protection.
- Un droit sur un dossier de la machine retiré à un profil arrête aussitôt les recherches, mais l'index peut relire ce dossier avec l'ancien droit jusqu'à la recherche suivante de la même conversation, 30 jours au plus. Ces vecteurs ne servent qu'à qui peut lire le document.
- Un secret d'une forme inconnue part avec le texte. Pour des documents qui ne doivent pas sortir, prenez un modèle local.
- Si un dossier reste injoignable, rien n'est effacé tant qu'il est dans l'index : 30 jours au plus.
