# Dans le REPL

La conversation dans le terminal : commandes, fichiers, touches, effort. [La CLI](../cli.md).

## Commandes du REPL

![CLI : /help](../../assets/screenshots/cli/help.png)

| Conversation | |
|---|---|
| `/new [agent]` | nouvelle conversation, avec un autre agent si on le nomme |
| `/sessions [n]`, `/resume [id]` | conversations récentes ; `/resume` seul ouvre une liste à filtrer |
| `/fork [titre]` | continue dans une copie, l'original ne bouge pas ; les fichiers de la session sont copiés quand c'est possible (sinon la CLI dit pourquoi, et la copie partage ceux de l'original) |
| `/title [texte]`, `/history [n]` | titre ; derniers messages |
| `/btw <question>` | une question à part : la réponse vient de la conversation, sans outil, et n'y est pas ajoutée |
| `/undo` | retire le dernier message et sa réponse ; les fichiers restent tels quels |
| `/retry` | relance un tour échoué ou interrompu |
| `/copy [n]` | copie la dernière réponse (ou la n-ième en partant de la fin) dans le presse-papiers, par la séquence OSC 52 : le terminal doit l'accepter (tmux : `set -g set-clipboard on`) ; 56 Kio au plus |
| `/export [fichier]` | écrit la conversation en Markdown (`neo-<session>.md` par défaut), lisible par le seul compte qui lance `neo` (sur un VPS, celui du service : donner un dossier où il peut écrire) ; n'écrase jamais un fichier |
| `/clear`, `/quit` | efface l'écran (la conversation continue) ; quitte (aussi Ctrl-D) |

| Travail | |
|---|---|
| `/code` | [mode Code](code.md#mode-code--code) |
| `/plan [on\|off\|demande]` | [mode plan](../cli.md#mode-plan) ; `/plan <demande>` l'active et envoie la demande |
| `/matrix [on\|off]` | [mode Matrix](#effort-et-mode-matrix) |
| `/diff [fichier]` | ce que l'agent a changé, depuis sa première écriture de chaque fichier (dans une session de code : depuis le début de la branche) |
| `/rollback [id]` | montre ce qui serait défait, demande, puis remet un fichier dans l'état d'avant une écriture ; l'état quitté est gardé aussi |
| `/review [quoi]` | demande une relecture des changements, sans rien modifier ; `/review sécurité` précise ce qui compte |
| `/init` | demande un `AGENTS.md` pour le dossier (améliore celui qui existe) |
| `/yolo`, `/permissions` | bascule les approbations ; règles de la session : approbations, dossiers, réseau |

| Modèle et contexte | |
|---|---|
| `/model [nom]` | choisit le modèle ; seul, un menu |
| `/effort [niveau\|auto]` | [durée de réflexion](#effort-et-mode-matrix) |
| `/fast [on\|off]` | palier prioritaire du fournisseur, si le modèle déclare un `fast_tier` |
| `/context` | ce qui remplit la fenêtre de contexte |
| `/compact [sujet]` | résume l'ancien pour faire de la place ; les messages résumés sont remplacés |
| `/usage` | jetons et coût de la conversation, et la part relue du cache du fournisseur |

| neo | |
|---|---|
| `/status` | session, modèle, modes, contexte, dossier |
| `/agents`, `/skills`, `/mcp`, `/memory` | agents et sous-agents ; commandes personnalisées et des skills ; serveurs MCP et leur état ; ce que neo retient |
| `/learn` | relit la conversation et garde l'utile (mémoire, skill) |
| `/doctor`, `/help` | contrôles de l'installation ; la liste |

`/diff` (hors session de code) et `/rollback` lisent les copies faites avant chaque écriture : il faut `tools.checkpoints.enabled: true` (voir [config.md](../config.md)). Ce qu'une commande shell a changé n'y est pas.

Les noms d'autres agents marchent aussi : `/branch`, `/rename`, `/side`, `/rewind`, `/continue`, `/reset`, `/compress`, `/reasoning`, `/cost`, `/stats`, `/checkpoint`, `/restore`, `/allowed-tools`, `/checkup`, `/exit`, `/q`. Une commande personnalisée ou un skill nommé `review` ou `init` passe avant la commande du même nom ; pour les autres, la commande l'emporte.

![CLI : /status et /context](../../assets/screenshots/cli/status.png)

## Fichiers, images et commandes dans un message

![CLI : @fichier et !commande](../../assets/screenshots/cli/input.png)

| À taper | Effet |
|---|---|
| `@chemin` | joint le fichier au message ; **Tab** le cherche dans le dossier (`@greet` trouve `src/greet.rs`), sans les fichiers ignorés par Git ; `@src/a.rs:10-20` ne prend que ces lignes, `@src/` joint la liste d'un dossier |
| `@image.png` | joint une image (PNG, JPEG, GIF, WebP) ; glisser le fichier sur le terminal marche aussi. Il faut un modèle qui voit (`routing.vision`) |
| `!commande` | la lance ici, vous-même, sans carte ; sa sortie part avec votre message suivant |

Chaque fichier joint est nommé sous le message, avec sa taille ; celui qui ne l'est pas aussi, avec la raison. Les fichiers qui portent des secrets (`.env`, clés, identifiants) sont **refusés**. Limites : 100 000 caractères par fichier, 300 000 par message, 8 images ; la sortie d'une commande est coupée à 30 000 caractères. Un `@nom` qui n'est pas un fichier reste du texte.

`!commande` tourne dans le dossier où `neo` a été lancé, avec vos droits et hors de tout isolement ; Ctrl-C l'arrête. Les clés des fournisseurs sont retirées de son environnement, pour qu'un `!env` ne les envoie pas au modèle. Chaque commande a son shell : `!cd` ne change rien à la suivante.

`-q` n'interprète ni `@` ni `!` : le message part tel quel.

## Touches et détails

Ctrl-C interrompt le tour en cours (la réponse partielle est enregistrée comme interrompue) ; un second Ctrl-C quitte aussitôt (code 130) ; à l'invite, Ctrl-C efface la ligne.

**Tab** complète les commandes, les modèles déclarés, les skills et les `@fichiers` ; une commande mal tapée propose la plus proche.

Pendant qu'un modèle ou un outil travaille, une ligne `thinking… 3s` (ou `running shell_exec… 12s`) le dit sur stderr ; elle n'apparaît que sur un terminal en couleurs, jamais avec `-Q`.

En quittant, la CLI affiche la commande qui reprend la conversation.

Les options du chat valent avant ou après `chat` (`neo -p work chat -q "…"`) ; devant une autre commande, elles sont refusées. Un message sans `-q` (`neo "bonjour"`) n'est pas envoyé : la CLI indique la bonne écriture.

## Effort et mode Matrix

![CLI : le sélecteur d'effort](../../assets/screenshots/cli/effort.png)

`/effort` seul ouvre un sélecteur : un panneau de LED allumé jusqu'au niveau choisi, d'autant plus vif que l'effort est élevé. ←/→ (ou un chiffre) changent de niveau, `a` revient à *auto* (le niveau médian du modèle), `m` bascule le mode Matrix, Entrée valide, Échap annule. Seuls les niveaux du modèle sont proposés.

`/effort high` règle sans ouvrir le sélecteur ; hors terminal, `/effort` affiche le niveau et la liste.

L'animation suit le terminal : demi-blocs en 24 bits ou 256 couleurs, blocs tramés en 16 couleurs, jauge fixe `[####----]` avec `NO_COLOR`, `TERM=dumb` ou `NEO_ASCII=1` ; elle s'arrête d'elle-même après 45 s sans touche.

`/matrix` active le **mode Matrix** pour la session (l'invite le rappelle : `matrix ❯`) : l'agent peut décomposer un travail entre plusieurs sous-agents et n'en rapporter que la synthèse (voir [web.md](../web.md) et [config.md](../config.md)). « mode Matrix » écrit dans un message, `-q` compris, vaut pour ce message.

![CLI : une dispersion en cours](../../assets/screenshots/cli/matrix.png)

L'invite revient quand le rapport est lu. Pendant ce temps, une ligne par phase montre un signe par agent ; Ctrl-C arrête les agents et garde dans la conversation ce qui est déjà fait. Une dispersion lancée depuis le terminal s'arrête avec lui ; lancée sur le serveur, elle survit à un redémarrage. Une délégation (`delegate_task`) encore au travail à la fin du tour est attendue de la même façon.
