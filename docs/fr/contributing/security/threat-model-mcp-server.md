# Modèle de menace : `neo mcp serve`

Périmètre : le serveur MCP de la CLI (`crates/cli/src/mcp_serve.rs`), l'accès aux routes sans port (`crates/server/src/local_api.rs`), `GET /api/projects/{id}/documents` (`crates/server/src/rest/projects.rs`, `rest/fs.rs`) et `POST /api/memory/entries` (`crates/server/src/rest/memory.rs`).

L'agent qui se branche (Claude Code, Cursor…) est choisi par la personne, mais **il n'est pas de confiance** : une page web ou un dépôt peut le piloter. Ce qu'il lit part chez le fournisseur de son modèle.

## Le parcours

1. L'agent lance `neo mcp serve` sous le compte de la personne et lui parle sur stdin/stdout. Aucun port n'est ouvert.
2. Sans `--server`, la commande ouvre le dossier de données, comme `neo chat`, et interroge le routeur HTTP du serveur **dans son processus**, avec un jeton tiré au démarrage.
3. Avec `--server`, elle se connecte comme `neo --server` et interroge les mêmes routes, avec les droits du login.

4. Avec `--write`, trois outils ajoutent un souvenir, une tâche ou un commentaire. Avant d'écrire, la commande demande l'accord de la personne au **programme** de l'agent (`elicitation/create`), avec le texte entier. Seule la réponse `accept` écrit ; le modèle n'a pas de moyen de la donner.

## Menaces et parades

| Menace | Parade | Test |
|---|---|---|
| Un agent piloté efface, écrit ou lance un tour | Huit outils, tous de lecture. Les trois qui écrivent n'existent pas sans `--write` ; aucun ne modifie ni n'efface | `another_agent_reads_the_same_neo_here_and_there`, `another_agent_writes_only_what_the_person_agreed_to` |
| Avec `--write`, il écrit sans que la personne le sache | Une question par écriture, posée par le programme et non par le modèle ; refus, silence de cinq minutes, appel annulé, programme parti ou qui ne sait pas demander : rien n'est écrit | `another_agent_writes_only_what_the_person_agreed_to`, `a_program_that_cannot_ask_writes_nothing` |
| Un souvenir injecté pilote ensuite neo (il ouvre chaque conversation) | La question le dit et montre tout le texte ; 2 000 caractères au plus ; l'écriture passe par le même contrôle que la mémoire de neo, qui refuse ce qui ressemble à une injection | `one_entry_is_added_and_the_others_stay` |
| Le texte accepté n'est pas celui qu'on a lu (caractères invisibles, sens inversé) | Les caractères cachés sont montrés dans la question | `another_agent_writes_only_what_the_person_agreed_to` |
| Une tâche ajoutée part toute seule chez un agent | Elle attend dans « À faire » ; la question dit quand elle partira tout de suite | même test |
| Un identifiant forgé (`../config`) atteint une autre route | Lettres, chiffres, `_` et `-` seulement ; chaque segment et chaque paramètre est encodé | même test |
| L'agent lit un autre profil ou un groupe non accordé | Un seul profil par lancement, choisi par la personne ; un outil hors de `--only` n'est ni listé, ni appelable | `another_agent_gets_only_what_was_allowed` |
| L'agent lit les conversations d'une autre personne sur un serveur partagé | Les routes jugent le login, comme pour la WebUI | `another_agent_gets_only_what_was_allowed`, tests de `governance.rs` |
| Le jeton local sert à un vrai serveur, ou se fait passer pour un login | Il ne vit que dans la mémoire de ce processus (seule son empreinte est comparée), un serveur ordinaire n'en a pas ; le login qu'il désigne contient une espace, qu'aucune connexion n'accepte | `the_token_of_this_process_is_nobody_else_s` |
| Une clé écrite dans une conversation part chez un autre fournisseur | Les motifs du masquage (`redact_derived`) passent sur tout ce qui sort, avant la coupe | `another_agent_reads_the_same_neo_here_and_there` |
| Un texte de neo donne des ordres à l'agent (injection) | Les instructions du serveur disent que les résultats sont des données ; c'est à l'agent d'en tenir compte | aucun : voir les risques |
| Une recherche sort du dossier du projet | Le chemin vient du projet, jamais de l'appelant ; le démon applique le confinement et la liste de refus | `another_agent_reads_the_same_neo_here_and_there`, `crates/tools/tests/documents.rs` |
| Une ligne sans fin remplit la mémoire | 1 Mio par message, quatre appels à la fois | aucun |

## Risques acceptés

- **Ce qui est lu est parti.** Un agent piloté peut envoyer ailleurs ce qu'il a lu dans neo. `--only` et `-p` réduisent ce qu'il voit ; rien ne le rattrape après.
- Sans `--server`, la commande lit tout le dossier de données, sans rôle ni isolement entre comptes : c'est déjà le cas de tout programme lancé par cette personne.
- Le masquage reconnaît des formes de secrets, pas tous les secrets.
- Avec `--write`, l'accord vaut ce que vaut le programme de l'agent : s'il accepte les questions d'office (mode sans surveillance, réglage de la personne), neo ne le voit pas. De même, une personne qui accepte sans lire laisse passer.
- L'injection par le contenu n'est pas arrêtée : une conversation ou un document hostile reste lisible par l'agent.
