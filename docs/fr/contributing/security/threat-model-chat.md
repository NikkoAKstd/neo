# Modèle de menace : Slack et Teams

`chat` laisse des comptes d'une autre plateforme lancer des tours d'agent et répondre à des cartes. Trois choses changent par rapport à l'interface : l'identité vient de dehors, la réponse sort de neo, et un canal est lu par des gens qui n'ont pas les droits de la personne qui demande.

Code : `crates/server/src/chat/` (`mod.rs` : identité, fils, cartes, limites ; `files.rs` : fichiers ; `slack.rs`, `teams.rs` : traduction), `rest/chat.rs`, `store/src/chat.rs`. Tests : `crates/server/tests/chat.rs`.

| Menace | Parade | Test |
|---|---|---|
| Appel qui ne vient pas de Microsoft | jeton vérifié avant tout effet : signature RS256 par une clé publiée et approuvée pour Teams, émetteur, audience, validité, `serviceUrl` égale à celle du jeton ; clés illisibles : refus | `only_a_token_of_microsoft_for_this_app_is_believed` |
| Adresse ouverte à Internet (réseau privé) : inondation, autres chemins | second Ingress limité au chemin exact de Teams (et aux webhooks si demandés), tout le reste 404 ; limite par adresse (`limit-rps`) ; un filtre par adresses de Microsoft n'est qu'une barrière de plus, jamais une preuve | `scripts/test-helm-chart.sh` (rendu seulement) |
| Jeton volé et rejoué avec une autre adresse de réponse | `serviceUrl` est dans le jeton signé ; https exigé | idem |
| Application ajoutée dans l'annuaire d'une autre entreprise | tenant comparé à chaque appel | idem |
| Faux messages Slack | reçus sur la connexion que neo a ouverte avec le jeton de l'application, vers `*.slack.com` seulement | (par construction) |
| Compte inconnu, nom ou adresse trompeurs | identité = identifiant du compte donné par la plateforme ; sans lien confirmé, seulement la marche à suivre, limitée à 5 par minute | `an_account_without_a_link_gets_the_way_to_make_one_and_nothing_else` |
| Code de liaison deviné, volé, ou envoyé par quelqu'un qu'on a trompé | 8 caractères tirés au hasard, 10 minutes, un seul usage, seule l'empreinte gardée ; la personne confirme ensuite dans neo le compte affiché | idem |
| Carte répondue par quelqu'un d'autre | le login du compte est jugé au clic, comme dans neo ; l'identifiant de la carte est aléatoire et lié au canal | `a_card_is_answered_in_the_thread_once`, `a_channel_is_closed_until_an_administrator_opens_it` |
| Clic rejoué, ou ancien | une carte se résout une fois ; aucune autorisation durable depuis un fil | `a_card_is_answered_in_the_thread_once` |
| Détail d'une action lu par tout un canal | message public sans détail ; la carte est éphémère (Slack) ou rendue à la seule personne qui demande (Teams) | `a_channel_is_closed_until_an_administrator_opens_it`, `a_card_in_a_personal_chat_and_in_a_channel_of_teams` |
| Fuite de ce que la personne a le droit de lire vers un canal | canaux fermés par défaut, ouverts un par un avec un agent choisi ; ni recherche dans les autres conversations, ni écriture de la mémoire ; l'agent est prévenu | idem |
| Agent détourné qui écrit ailleurs | aucun outil d'envoi ; la destination est fixée par le message reçu ; `send_message` refuse toujours ces plateformes | `a_thread_is_a_conversation_of_neo` |
| Réponse piégée : `@channel`, aperçu de lien ou image qui appelle un serveur | mentions et images neutralisées, aperçus désactivés, secrets masqués | `a_thread_is_a_conversation_of_neo`, `chat/format` |
| Accès retiré pendant un tour | le tour s'arrête ; lien et login revérifiés avant d'envoyer la réponse | `whoever_loses_access_during_a_turn_gets_no_answer` |
| neo télécharge n'importe quelle adresse, ou y envoie son jeton | fichiers d'un message adressé à neo par un compte lié seulement ; adresses `https` de `*.slack.com`, de `*.sharepoint.com` (sans jeton) ou du service signé par Microsoft ; aucune redirection suivie | `the_files_of_a_message_reach_the_agent_and_the_others_are_told`, `a_file_is_only_downloaded_for_a_linked_account_that_calls_neo`, `only_an_address_of_slack_gets_the_token`, `a_file_comes_from_sharepoint_and_the_token_goes_to_the_service_alone` |
| Fichier énorme, faux ou piégé | 6 par message, taille comptée pendant le téléchargement, image jugée sur ses octets ; rien n'est ouvert par le serveur | `the_files_of_a_message_reach_the_agent_and_the_others_are_told` |
| Fichier qui donne des ordres à l'agent | le message est marqué : contenu non fiable (`security.taint`), dit sur les cartes suivantes | idem, `files_from_a_chat_taint_the_history` |
| Nom de fichier trompeur | nettoyé, sur une seule ligne ; rangé sous un nom unique, sans remplacer celui d'une autre conversation du même agent | `a_name_cannot_close_the_line_it_is_on` |
| Fichier d'un agent lu par tout un canal | envoyé seulement dans une conversation privée ; ce sont les artefacts du tour, secrets masqués dans le texte ; une image vient de l'espace de cette conversation, et d'aucune autre | `what_the_agent_presents_goes_to_a_private_chat_and_never_to_a_channel`, `a_media_file_is_one_of_the_conversation` |
| Fichier proposé dans Teams, pris par quelqu'un d'autre ou envoyé ailleurs | clé aléatoire, un seul usage, un jour ; même compte, même conversation, login et droit revérifiés ; déposé seulement sur `*.sharepoint.com` | `a_file_of_a_private_chat_of_teams_and_one_taken_back`, `a_file_goes_to_no_other_address_than_those_of_microsoft` |
| Message livré deux fois | identifiant d'événement noté avant tout effet | `delivered_twice_done_once_and_programs_are_not_read` |
| Deux bots qui se répondent sans fin | messages de programmes ignorés | idem |
| Déluge de messages, dépense | limite par login et par minute, 5 messages en attente par fil, budgets habituels | `chat/mod` |
| L'agent ouvre un canal ou un compte | `chat` est au plancher de l'outil `config` | `config_edit` |

## Ce qui reste

- Un fichier envoyé par l'agent est ensuite conservé par Slack, ou dans le OneDrive de la personne : le retirer de neo ne l'y retire pas. Les secrets ne sont pas cherchés dans une image ni une vidéo.
- Ce qui est écrit dans un fil est conservé par Slack ou Microsoft, et lisible par leurs administrateurs.
- Un membre d'un canal ouvert lit ce que l'agent répond, y compris ce que l'agent a lu dans ses documents. La consigne de prudence donnée au modèle n'est pas une garantie : seul le choix de l'agent en est une.
- Qui prend le compte Slack ou Teams d'une personne parle en son nom et répond à ses cartes, jusqu'au retrait du lien.
- Un message n'est traité qu'au plus une fois : si neo s'arrête au mauvais moment, le fil est prévenu, et la personne renvoie.
- Rien n'a encore été essayé contre les vrais services. [Les tests pour le faire](../connector-tests.md) sont prêts et attendent des comptes de test.
