# Oracle : un seul assistant qui pilote Neo

Oracle est un interlocuteur unique : vous lui dites ce que vous voulez (« écris l'article 3 du blog », « prépare la
newsletter », « où en est-on ? »), et Oracle fait le reste. Oracle choisit le bon projet (ou en crée un), confie le
travail à une session (une nouvelle, ou une session récente du même sujet), récupère la réponse quand la session a
fini et vous la rapporte dans la même conversation. Plus besoin de penser aux projets, aux sessions ni aux commandes.

L'idée vient de la fonction « Jarvis » de [harness-maxxing](https://github.com/makushingu/harness-maxxing) ; Oracle en
est une réimplémentation en Rust sur les briques de neo (sessions, tours en arrière-plan du Kanban, cartes
d'approbation), sans reprise de code. Le nom vient de *Matrix* : l'Oracle est celle que Neo va consulter dans sa cuisine, et qui lui
offre un cookie (l'icône du mode). Jusqu'à la version 0.61, ce mode s'appelait Iris ; ses notes, ses réglages et son
tableau du travail ont été gardés.

![Oracle : la conversation avec l'assistant qui pilote Neo, et le travail confié à des sessions](../assets/screenshots/web/oracle.png)

## L'activer

Page **Oracle** du rail (deuxième entrée, sous Chat) → **Activer Oracle**. L'activation crée l'agent **`oracle`**, fourni
par neo : sa personnalité (`SOUL.md`), sans modèle propre (le modèle global sert) ni droits particuliers.
Modifiez-le comme n'importe quel agent (page **Agents**) : il n'est jamais réécrit ; supprimé, il est recréé la
prochaine fois qu'Oracle en a besoin.

Deux agents sont réglés à part (engrenage de la page) :

| Réglage | Défaut | Ce qu'il décide |
|---|---|---|
| **Agent d'Oracle** (`profile`) | `oracle` | sa conversation, le brief, la passe de nuit : personnalité, modèle, mémoire |
| **Agent de travail** (`work_profile`) | `neo` | les projets et les sessions qu'Oracle consulte, reprend et ouvre, avec les droits de cet agent |

Oracle ne contourne jamais le plancher de sécurité ni les droits d'un agent.

**Mémoire** : par défaut, une seule mémoire sert tous les agents, Oracle compris. Avec `memory.per_profile`, chaque
agent a la sienne : la conversation d'Oracle utilise alors celle de `oracle` et ses notes, pas celle de l'agent de travail.

**Ce qu'Oracle ne fait pas elle-même** quand les deux agents diffèrent : sa conversation n'a ni `session_search` ni
`cronjob_manage` (ils n'agissent que pour l'agent de la session), et ses outils de fichiers ne voient que son propre
espace. Elle confie ces demandes à une session.

**Mise à jour** d'une installation d'avant 0.59.0 : l'ancien `profile` devient `work_profile`. S'il valait
`default`, Oracle passe sur l'agent `oracle` et ouvre une nouvelle conversation ; s'il avait été changé, Oracle y reste
(cet agent peut avoir des droits plus stricts). Le tableau, les notes et les horaires sont gardés.

## La page

- **La conversation**, à gauche : on écrit à Oracle comme dans n'importe quelle conversation. Oracle répond court, dans votre langue, et dit
  ce qu'il a lancé. La conversation est une session cachée (`source = 'oracle'`) : elle n'apparaît ni dans la liste des
  conversations ni dans la recherche.
- **Travail**, à droite (icône tableau) : tout ce qu'Oracle a confié, en trois groupes : **Attend votre décision**
  (la session a une carte d'approbation ouverte), **En cours**, **Répondu** (réponse, échec, ou session reprise par
  vous). **Ouvrir** amène la session dans le Chat : écrivez-y pour reprendre la main. **Terminé** clôt le travail.
- **Nouvelle conversation** repart d'un contexte vide (chaque tour coûte moins) ; le travail en cours continue de
  rapporter dans la nouvelle. Oracle garde ce qui compte dans ses **notes**.
- **Réglages** (engrenage) : les deux agents, les interrupteurs ci-dessous, les heures du brief et de la passe de nuit, **Brief
  maintenant**, **Passe de nuit maintenant**, les notes (modifiables), et **Désactiver Oracle**.

![Oracle : les réglages, dont l'agent d'Oracle et l'agent de travail](../assets/screenshots/web/oracle-settings.png)

## Comment le travail revient

Chaque session à qui Oracle confie un tour a une ligne au tableau. Le prompt qu'elle reçoit se termine par une
consigne : finir par un compte rendu court (ce qui est long va dans un fichier dont elle donne le chemin).

Le tour
tourne en arrière-plan, comme un worker Kanban ; quand il finit, sa réponse revient d'elle-même dans la conversation
d'Oracle, sous la forme d'un message replié **Rapport #N · titre · a répondu** (ou *a échoué*) ; plusieurs rapports
arrivés pendant qu'Oracle était occupé partent ensemble. Oracle vous dit ce qui compte et décide de la suite.

- Une session confiée qui demande une **approbation** passe *Attend votre décision* : ouvrez-la, répondez à la
  carte, le tour reprend. Sans réponse en 6 heures, la carte est refusée et le travail est marqué en échec.
- Si vous **interrompez** le tour depuis la session, le travail est marqué *reprise par vous* et ne rapporte plus.
- Oracle suit un même travail au plus **8 tours** (`max_rounds`) : au-delà, il vous demande.
- Un redémarrage du serveur marque *a échoué* les travaux qui tournaient (sans rapport).

En [mode entreprise](enterprise.md#les-tâches--au-nom-de-qui-elles-travaillent), un travail demandé par une personne est fait en son nom (rôle, budget, accords) et sa session est la sienne, lisible par l'équipe ; Oracle ne la poursuit jamais pour quelqu'un d'autre. Le brief du matin et la passe de nuit restent ceux de l'équipe.

## Reprendre une session existante

Avec **Reprendre les sessions existantes** (activé), Oracle regarde d'abord les sessions de l'agent de travail actives dans les
30 derniers jours : si l'une traite le même sujet, le travail y va, avec son contexte. Jamais une session d'un autre
agent, jamais une session dont un tour tourne, jamais une session où vous avez écrit depuis moins de 30 minutes.
Dans le doute : une nouvelle session.

## Ranger le travail fini

Avec **Archiver les sessions terminées** (activé), clore un travail range aux archives la session qu'Oracle avait
ouverte pour lui, sauf si vous y avez écrit. Une session qu'Oracle n'a fait que reprendre n'est jamais archivée.

## Brief du matin et passe de nuit

- **Brief du matin** (08:00 par défaut) : ce qui vous attend, le travail en cours, ce qui s'est terminé, et 2 ou 3
  propositions. Avec **Nouvelle conversation chaque matin** (activé), chaque jour commence par une conversation neuve
  avec le brief.
- **Passe de nuit** (03:30 par défaut) : une session cachée à part relit le tableau, les sessions récentes et les
  projets, puis réécrit les **notes** d'Oracle (reprises dans le prompt de chaque nouvelle conversation). Elle ne lance
  aucun travail, et elle est sautée quand rien n'a bougé depuis la précédente.

Les heures sont celles du fuseau du serveur (ou `timezone`). Une heure vide désactive le brief ou la passe. Activer
Oracle ne déclenche ni l'un ni l'autre tout de suite : chacun part à sa prochaine heure (et seulement dans les deux
heures qui la suivent : un serveur démarré à 15 h ne fait pas le brief de 8 h).

## Votre journée : agenda et e-mails

Avec un agenda et une boîte mail, le brief commence par vos rendez-vous du jour et par les messages non lus depuis la
veille qui demandent une réponse. Oracle peut aussi les consulter quand vous lui parlez (« qu'ai-je jeudi ? », « résume
le message de Léa »).

Réglages d'Oracle (engrenage) › **Votre journée**. Chaque ajout est essayé avant d'être gardé ; le premier ouvre une
nouvelle conversation, qui a les outils pour lire. Il faut un coffre avec une clé ([`vault.key_file`](config.md)).

![Oracle : ajouter une boîte mail](../assets/screenshots/web/oracle-mail.png)

**Un agenda** se lit par son adresse iCal (`https://….ics`, ou `webcal://`), dix au plus :

| Service | Où trouver l'adresse |
|---|---|
| Google Agenda | Paramètres de l'agenda › Intégrer l'agenda › **Adresse secrète au format iCal** |
| Outlook, Microsoft 365 | Paramètres › Calendriers partagés › **Publier un calendrier** › lien ICS |
| iCloud | Partager le calendrier › **Calendrier public** |
| Nextcloud | Menu du calendrier › **Copier le lien d'abonnement** (ajoutez `?export`) |

Qui connaît cette adresse lit l'agenda : Neo la garde dans le coffre et ne l'affiche plus. Google peut mettre plusieurs
heures à y reporter un changement.

**Une boîte mail** se lit par IMAP, en TLS (port 993, ou `serveur:port`). Gmail, iCloud, Yahoo et Fastmail demandent un
**mot de passe d'application**, à créer dans les réglages de sécurité du compte. Les comptes **Microsoft** (Outlook.com,
Microsoft 365) n'acceptent plus de mot de passe pour IMAP : ils ne marchent pas ici. Seule la boîte de réception est lue.

**Lecture seule, dans le code** : la boîte est ouverte avec `EXAMINE` et les messages lus avec `BODY.PEEK`. Aucune
commande qui envoie, déplace, supprime ou marque comme lu n'existe. Une adresse d'agenda ne permet que de lire. Oracle
ne peut écrire qu'une chose, si vous le permettez, un brouillon :

**Les brouillons.** Avec **Préparer des brouillons** (désactivé par défaut, affiché une fois la boîte ajoutée), Oracle peut
déposer une réponse dans le dossier des brouillons de la boîte : demandez-la (« réponds à Léa que jeudi me va »), ou
trouvez-en quelques-unes prêtes après le brief du matin. **Il n'envoie jamais rien** : neo n'a aucun moyen d'envoyer un
e-mail. Vous relisez le brouillon dans votre messagerie habituelle, le changez et l'envoyez vous-même.

- Une réponse va à qui a écrit le message (son adresse de réponse) : le modèle donne le numéro du message, pas
  l'adresse. Pendant le brief, que personne ne regarde, il ne peut écrire à personne d'autre.
- Le brouillon est en texte simple, sans pièce jointe ni destinataire caché ; 30 par jour au plus.
- Le dossier des brouillons est cherché quand vous activez le réglage ; une boîte qui n'en a pas le refuse.

**Ce que d'autres vous écrivent n'est pas une consigne.** Un message peut essayer de donner des ordres à l'agent :

- pendant le brief, que personne ne regarde, Oracle ne peut lancer aucun travail après avoir lu vos messages : il le
  propose, et vous décidez ;
- un travail lancé ensuite porte une marque : ses cartes d'approbation disent qu'il vient d'une conversation qui a lu
  des e-mails, et `security.taint: strict` redemande alors chaque accord ;
- les caractères invisibles sont retirés des messages.

**Où vont ces données** : les rendez-vous et les extraits de messages qu'Oracle lit partent au fournisseur du modèle de
son agent, et restent dans sa conversation, sur votre serveur. Les pièces jointes ne sont pas ouvertes (leur nom est
donné). En mode entreprise, la conversation d'Oracle est partagée : la boîte d'une personne (une adresse qui est un login du serveur) est refusée, et une boîte connectée auparavant n'est plus lue. Une boîte d'équipe peut être connectée.

## Ce que ça coûte

Oracle utilise le modèle de son agent comme n'importe quelle session : un tour par message, un tour par rapport qui
revient (ou par lot de rapports), le brief et la passe de nuit. Pour dépenser moins : videz l'heure du brief ou de la
passe de nuit, et laissez **Nouvelle conversation chaque matin** activé (contexte court).

## Les outils d'Oracle

Offerts **seulement** aux sessions d'Oracle (gelés à leur création) et refusés à toute autre session qui les
appellerait ; jamais à un sous-agent (`delegate_task`). Ils ne touchent jamais l'hôte (ils lisent l'état et lancent
des tours) : ils existent même avec `tools.enabled: false`, et les sessions qu'Oracle ouvre n'ont alors que les outils
du serveur (skills, mémoire), comme toute autre session.

| Outil | Rôle |
|---|---|
| `oracle_overview` | projets de l'agent de travail, sessions des 30 derniers jours (avec leur projet et si un tour tourne), tableau du travail |
| `oracle_delegate` | confie un tour : `work_id` (suite d'un travail), `session_id` (session à reprendre) ou `project` (nouvelle session dans son dossier) |
| `oracle_work` | le tableau, ou un travail avec son dernier rapport en entier |
| `oracle_close` | clôt un travail (et archive sa session, selon le réglage) |
| `oracle_project_create` | crée un projet de l'agent de travail ; avec un dossier de l'hôte, une carte d'approbation le montre |
| `oracle_notes` | lit, remplace ou complète les notes |
| `oracle_agenda` | les rendez-vous d'un ou plusieurs jours ; offert quand un agenda est ajouté |
| `oracle_mail` | les messages récents avec un extrait, ou un message en entier ; offert quand une boîte est ajoutée |
| `oracle_draft` | dépose un brouillon dans la boîte (`uid` : le message auquel il répond ; ou `to` et `subject`) ; n'envoie jamais ; offert avec **Préparer des brouillons** |

La passe de nuit n'a que `oracle_overview`, `oracle_work` et `oracle_notes`.

## API

| Méthode | Chemin | Effet |
|---|---|---|
| `GET` | `/api/oracle[?closed=1]` | réglages, conversation courante (créée si Oracle est actif), tableau, notes |
| `PUT` | `/api/oracle/settings` | fusionne des réglages (administrateur seulement) |
| `POST` | `/api/oracle/settings/calendars` | ajoute un agenda (`{"name","url"}`), administrateur seulement |
| `DELETE` | `/api/oracle/settings/calendars/{id}` | retire un agenda et son adresse |
| `PUT`, `DELETE` | `/api/oracle/settings/mail` | règle (`{"host","port","user","password"}`) ou retire la boîte mail |
| `POST` | `/api/oracle/conversation` | nouvelle conversation |
| `POST` | `/api/oracle/brief` | brief tout de suite |
| `POST` | `/api/oracle/night` | passe de nuit tout de suite |
| `POST` | `/api/oracle/work/{id}/close` | clôt un travail |
| `PUT` | `/api/oracle/notes` | remplace les notes (`{"text": "…"}`) |

Réglages (`PUT /api/oracle/settings`, toutes les clés facultatives) : `enabled`, `profile`, `work_profile`, `ask_first`,
`continue_sessions`, `archive_done`, `daily_reset`, `brief_time` et `night_time` (`HH:MM` ou vide), `timezone`
(IANA, vide : celui du serveur), `max_rounds` (1 à 50), `mail_drafts`. Changer `profile`, `work_profile` ou `mail_drafts` fait démarrer une nouvelle conversation.

## Dans le terminal : `neo oracle`

La CLI ouvre la même base que le serveur et fait tourner Oracle dans son propre processus, comme `neo chat`.

![CLI : neo oracle, réglages, notes et tableau du travail](../assets/screenshots/cli/oracle.png)

| Commande | Effet |
|---|---|
| `neo oracle` / `neo oracle status [--all] [--json]` | réglages, conversation courante, notes, tableau (`--json` : l'objet que lit la page) |
| `neo oracle say "…"` (`-` : stdin) | un message à Oracle ; sa réponse s'affiche, puis les rapports du travail qu'elle a lancé et ce qu'elle en fait |
| `neo oracle brief` | le brief du matin, tout de suite, dans la conversation courante |
| `neo oracle night` | la passe de nuit, tout de suite ; affiche le nombre de lignes des notes réécrites |
| `neo oracle new` | nouvelle conversation |
| `neo oracle work [--all]` (`board`) | le tableau, avec le début de chaque rapport |
| `neo oracle show N` | un travail en entier : session, tours, dates, dernier rapport |
| `neo oracle close N` | clôt un travail (archivage comme sur la page) |
| `neo oracle notes [--set "…" \| --append "…"]` | lit, remplace (`-` : stdin) ou complète les notes |
| `neo oracle on` / `off` | allume ou éteint Oracle |
| `neo oracle set CLÉ VALEUR` | un réglage (`true`/`false`, un nombre, sinon du texte ; `""` coupe une heure) |

Le travail délégué tourne dans le processus de la commande : `say` et `brief` attendent donc ses rapports avant de
rendre la main (un message sur stderr dit combien il en reste). Ctrl-C arrête l'attente ; le travail encore en cours
passe « échoué ». Le brief et la passe de nuit programmés restent l'affaire du serveur (la CLI ne lance pas la boucle).
Évitez de parler à Oracle depuis la CLI et depuis la page au même moment : ce sont deux processus sur la même
conversation.

## Côté code

- `crates/store/src/oracle.rs` et la migration `0074_oracle.sql` : tables `oracle_state` (réglages, conversation
  courante, notes, dates du brief et de la passe) et `oracle_work` (le tableau).
- `crates/server/src/oracle/` : le service (conversation, délégation, suivi des tours, livraison des rapports, brief et
  passe de nuit) et les outils `oracle_*`. Sa boucle est lancée par `main` avec le Kanban.
- `crates/server/src/oracle/day/` : la journée de la personne. `ics.rs` lit un agenda et ses répétitions, `imap.rs` la
  boîte mail, `mod.rs` ce que les outils en rendent.
- `crates/server/src/rest/oracle.rs` : l'API ; `web/src/components/Oracle.tsx` et `web/src/lib/oracle.ts` : la page ;
  `crates/cli/src/oracle.rs` : `neo oracle`.
- Tests : `crates/server/tests/oracle.rs` (délégation → rapport → clôture, outils réservés), `crates/cli/tests/oracle.rs`
  (`say` → délégation → rapport, tableau, notes, passe de nuit), `web/src/lib/oracle.test.ts`.

## Différences avec Jarvis

La CLI (`neo oracle`) fait tourner Oracle dans son processus au lieu de parler à un démon ; pas de relais Telegram, pas de modèle distinct pour la passe de
nuit (elle tourne sur le modèle de l'agent d'Oracle, `routing` s'applique comme pour toute session), pas d'effort réduit pour
les rapports ; un projet n'a pas de « topics » : Oracle s'appuie sur les projets et les sessions de neo.
