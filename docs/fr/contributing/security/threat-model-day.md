# Modèle de menace : agenda et e-mails d'Oracle

Oracle lit des agendas (adresses iCal) et une boîte de réception (IMAP). Deux choses entrent : des **secrets** qui ouvrent la vie d'une personne, et des **textes écrits par n'importe qui**, puisqu'il suffit de connaître une adresse pour y envoyer un message.

Code : `crates/server/src/oracle/day/` (`ics.rs`, `imap.rs`, `mod.rs`), `oracle/tools.rs` (outils), `rest/oracle.rs` (réglages).

| Menace | Parade | Test |
|---|---|---|
| L'agent envoie, supprime ou marque un message | aucune commande IMAP qui écrit n'existe : `EXAMINE`, `UID SEARCH`, `BODY.PEEK` ; aucun client SMTP ni CalDAV | `a_mailbox_is_read_without_changing_anything` |
| Un message donne des ordres à l'agent | les deux outils sont des sources non fiables (`security.taint`) ; pendant le brief, que personne ne regarde, `oracle_delegate` et `oracle_project_create` refusent après une lecture ; un travail lancé ensuite porte la marque dans sa propre session | `the_brief_reads_the_calendar_and_starts_nothing_from_it` |
| Consigne cachée dans un message | caractères invisibles et marques de sens retirés ; HTML rendu en texte | `a_message_reads_as_text_whatever_its_form` |
| Vol de l'adresse d'un agenda ou du mot de passe | dans le coffre, jamais dans la base, une réponse, une erreur ni un journal ; masqués dans tout ce que l'agent montre | `the_brief_reads_the_calendar_and_starts_nothing_from_it`, `a_refusal_is_said_in_the_words_of_the_server_without_the_password` |
| Mot de passe envoyé à un autre serveur | TLS dès le premier octet, certificat vérifié, rien n'est dit avant ; changer de serveur demande de redonner le mot de passe ; administrateur seulement | `a_mailbox_that_does_not_open_is_not_kept` |
| Une adresse d'agenda vise le réseau interne | `https` seulement (`http` pour cette machine), redirections comprises ; administrateur seulement ; la réponse doit être un agenda, et n'est jamais montrée telle quelle | `only_a_secure_address_is_a_calendar` |
| Réponse énorme, répétition sans fin | tailles, lignes, nombre d'événements et de jours essayés bornés ; délai de 25 s | `a_hostile_server_cannot_fill_the_memory`, `an_endless_feed_is_cut_short` |
| Pièce jointe piégée | jamais ouverte : son nom seul | `a_message_reads_as_text_whatever_its_form` |

## Ce qui reste

- Le modèle peut se laisser influencer par un message dans ce qu'il **écrit** : un brief peut présenter comme urgent ce qui ne l'est pas.
- Les textes lus partent au fournisseur du modèle de l'agent d'Oracle, et restent en clair dans la base avec la conversation.
- En mode entreprise, la conversation d'Oracle n'a pas de propriétaire : les personnes qui ouvrent Oracle voient ce qu'il a lu.
- Une adresse iCal secrète ne se révoque que chez le service qui l'a donnée.
