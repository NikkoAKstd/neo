# Modèle de menace : un écran pour l'agent (`computer`)

Guide : [docs/fr/computer-use.md](../../computer-use.md). Code : `crates/desktop/` (écran, souris, clavier, règles du prêt), `crates/tools/src/daemon/desktop/` (bureau isolé), `crates/server/src/computer/` et `crates/server/src/agent_tools/computer.rs` (cartes, partage), `crates/cli/src/computer.rs` (`neo computer share`). Tests : `crates/desktop/tests/x11.rs`, `crates/tools/tests/desktop.rs`, `crates/server/tests/computer.rs`, `crates/cli/tests/remote.rs`.

On suppose que **ce qui est à l'écran est hostile** et que le modèle peut être trompé par ce qu'il lit. L'outil est désactivé par défaut, sous ses deux formes.

## Le bureau isolé

| Menace | Réponse |
|---|---|
| **Un programme du bureau atteint le serveur ou le réseau interne** | Espaces de noms utilisateur, réseau et processus à lui ; seule sortie, le proxy filtrant du navigateur (adresses publiques, `web.policy`, `tools.network`) |
| **Il lit les secrets ou les fichiers d'un autre** | Il ne voit que l'espace de travail de la conversation, un dossier personnel vide effacé à la fermeture et les programmes du système. Pas de D-Bus de session, aucun compte |
| **Une autre commande du démon lit ou pilote cet écran** | Affichage protégé par un cookie tiré au hasard, sans port réseau |
| **Le modèle lance une commande** | Il nomme un programme de la liste et un fichier de l'espace de travail. Aucune ligne de commande |
| **La personne et l'agent agissent en même temps** | Quand elle prend la main, l'agent attend ; ensuite son action est abandonnée et il doit regarder de nouveau |
| **Une démonstration emporte un secret** (`computer/demo.rs` : la personne montre une tâche) | Les gestes restent en mémoire, visibles d'elle seule, jusqu'à ce qu'elle les ait relus ; un texte qui ressemble à un mot de passe est caché d'office, et le modèle n'en reçoit que la mention. Un texte caché ou retiré est aussi effacé des titres et des autres textes, et les images prises après lui sont écartées. Les images envoyées sont réduites au tour de chaque clic |
| **Une page vue pendant une démonstration parle à l'agent** | Titres nettoyés et bornés, consigne de les traiter comme des données, et la conversation est marquée comme ayant lu du contenu extérieur (`DEMO_MARK`) |
| **Épuisement** | 2 Gio par bureau, deux bureaux par démon, fermeture après inactivité |

« Pour la session » couvre tout le bureau : une carte par clic ne serait plus lue, et l'isolement borne ce qui peut arriver.

## L'ordinateur de la personne

Ici, rien n'est isolé : l'agent agit avec les comptes de la personne. La protection tient à ce qu'on prête, à qui, et à la vérification faite sur place.

| Menace | Réponse |
|---|---|
| **L'agent se donne lui-même un accord** en cliquant sur la carte affichée dans un navigateur ouvert | Les fenêtres dont le titre est celui de neo sont noires et refusées, même avec `--only` |
| **Vol de mots de passe** | Gestionnaires, trousseaux et fenêtres d'authentification du système : noirs et refusés, même avec `--only` |
| **Sortir du programme accordé** pour atteindre tout l'ordinateur | Terminaux et réglages système refusés sauf s'ils sont nommés ; raccourcis du système refusés ; un glisser reste dans un seul programme |
| **Une carte qui ment** : le modèle nomme un programme et clique dans un autre | Le nom vient de l'ordinateur. Il est revérifié là-bas juste avant le geste, et tous les 40 caractères d'un texte ; si la fenêtre a changé, rien n'est fait |
| **Une fenêtre qui bouge pendant la capture** laisse voir ce qui devait être caché | Les fenêtres sont relues après l'image ; en cas de mouvement, l'image est refaite, puis noircie aux deux endroits |
| **La conversation d'un autre** se sert de l'ordinateur | Le partage n'appartient qu'au compte qui l'a ouvert ; seules ses conversations l'atteignent, une à la fois, et lui seul peut répondre à ces cartes |
| **Personne ne regarde** : tâche planifiée, sous-agent, webhook | Refusé |
| **Oublier de couper** | Le partage vit avec la commande : Ctrl-C, terminal fermé ou connexion perdue, et le serveur n'a plus rien. Il ne se rouvre pas seul |
| **Un geste qui continue après « Arrêter »** | Le serveur l'annonce à l'ordinateur, qui s'interrompt (le bouton de la souris est toujours relâché) |

**Risques qui restent.**

- **Un secret montré pendant une démonstration** et non reconnu part au fournisseur du modèle si la personne ne le cache pas, en texte ou dans une image.
- **Un serveur compromis** peut demander n'importe quel geste sur les programmes prêtés, sans carte. Les règles locales (fenêtres refusées, `--only`, souris qui bouge) tiennent toujours.
- **Un administrateur du serveur** peut écrire dans la conversation d'un autre : après un accord « pour la session », ses demandes se servent des programmes accordés.
- **Les listes de programmes sensibles sont des noms.** Un gestionnaire peu connu, ou une extension de navigateur, n'est pas reconnu. Un éditeur de code avec terminal intégré non plus. `--only` est la réponse sûre.
- **La page de neo est reconnue à son titre** : une page intégrée dans une autre ne le serait pas.
- **Les images partent au fournisseur du modèle.** Ce qui est visible et prêté lui est envoyé.
- **macOS** : les règles sont les mêmes, mais le pilote n'a pas été éprouvé sur un vrai Mac.
