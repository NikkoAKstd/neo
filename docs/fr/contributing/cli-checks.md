# Vérifier la CLI `neo` à la main

**Pas encore déroulée.** Les tests automatiques (`crates/cli/tests/e2e.rs`) couvrent le noyau, les cartes, le REPL avec un terminal scripté et le binaire en mode `-q` ; ils ne couvrent ni l'éditeur de ligne ni Ctrl-C sur un TTY, ni un vrai modèle. À dérouler dans un terminal, avec un `config.yaml` valide et la clé du modèle (`.env` ou variable d'environnement). Pour les outils : `tools.enabled: true` et `neo-toolrunner` joignable ([serveur Linux](../installation/vps-linux.md)).

## 1. Nom et compatibilité

- [ ] `command -v neo` rend le binaire de cette compilation (pas un autre `neo` du `PATH`) ; `neo --version` affiche la version de `Cargo.toml`.
- [ ] `neo chat -q "dis bonjour" -Q` : seule la réponse sur stdout (`| cat` le confirme), code de sortie 0.
- [ ] Un outil client de hermes-agent (script, alias, extension d'éditeur) qui appelle `neo chat -q …`, `neo --continue` ou `neo sessions list` fonctionne. Noter toute option qu'il utilise et que la CLI refuse.

## 2. REPL

- [ ] `neo` : bannière (modèle, id de session), invite `❯`, la réponse s'affiche au fil de l'eau, pied `[N in / M out tokens]`.
- [ ] Flèche haut : rappelle la ligne précédente ; édition de ligne (début/fin, Ctrl-A/E) ; saisie multi-octets (accents, emoji) correcte.
- [ ] Ctrl-C à l'invite : efface la ligne, le REPL continue ; Ctrl-D quitte (code 0).
- [ ] Ctrl-C pendant une longue réponse : `[interrupted]`, la session reste utilisable ; `/history 2` montre la réponse partielle.
- [ ] Deux Ctrl-C rapprochés pendant un tour : sortie immédiate, code 130, terminal rendu en l'état (pas de mode brut resté).
- [ ] `/help`, `/sessions`, `/title`, `/model`, `/usage`, `/new`, `/resume <début d'id>`, `/quit` répondent comme documenté (`docs/fr/cli.md`).
- [ ] `/yolo` puis une commande risquée : pas de carte ; `rm -rf /` reste refusé (plancher).

## 3. Cartes et outils

- [ ] Demander une commande qui touche un fichier : la carte s'affiche (commande exacte), `o` l'exécute, la ligne `✓ shell_exec` apparaît sur stderr.
- [ ] Même demande, réponse vide / `d` / Ctrl-C / Ctrl-D : refus, le modèle en est informé et répond.
- [ ] `s` (session) : la même commande n'est plus demandée dans cette session ; `a` (toujours) : plus demandée tant que le processus vit.
- [ ] Laisser expirer une carte (`tools.approval_timeout_s` court) : refus « no answer in time ».
- [ ] Un skill qui appelle `clarify` avec des choix : numéro et texte libre acceptés.
- [ ] `echo "ls" | neo -q "lance ls"` sans `--yolo` : refus (« input is not a terminal »), avec `--yolo` : exécuté.
- [ ] Un sous-agent (`delegate_task`) qui demande une approbation : la carte apparaît dans le terminal. (Non couvert par les tests.)

### Sur la machine (`neo --tools local`, dans un dossier de projet jetable)

- [ ] La bannière dit que rien n'est isolé, et dans quel dossier l'agent travaille ; sans l'option, pas de fichiers ni de commandes.
- [ ] Demander un changement : la carte montre le diff ; `v` affiche la fin d'un long diff ; `o` écrit le fichier.
- [ ] Demander un fichier hors du dossier, puis `.env` : refusés sans carte.
- [ ] Un script (`execute_code`) qui appelle `write_file` : une carte pour le script, une autre pour l'écriture.
- [ ] `/matrix`, un travail en plusieurs parties, puis Ctrl-C pendant que des commandes tournent : `ps` n'en montre plus aucune. De même en fermant la fenêtre du terminal.

## 4. Sessions partagées avec l'app

- [ ] Une session créée par `neo` apparaît dans la WebUI (titre = début du premier message) ; la reprendre avec `neo -r <id>` continue la même conversation.
- [ ] `neo sessions list`, `show`, `rename` (visible dans l'app), `delete -y` (disparaît de l'app).
- [ ] `neo -c` reprend la dernière session ; sans session : « no session to continue », code 1.
- [ ] `neo -m inconnu -q x` : « unknown model … », code 1 ; `-m <nom déclaré>` change le modèle de la session créée.

## 5. Sans serveur

- [ ] `neo-server` arrêté : tout ce qui précède marche (aucun port n'est ouvert : `ss -ltnp | grep neo` ne montre rien).
- [ ] `neo-server` démarré en parallèle : les deux processus partagent la base sans erreur (sessions différentes).

## 6. Sur un serveur Linux (enveloppeur `deploy/neo-cli-wrapper.sh`) : pas encore déroulée

À faire sur un vrai VPS après `install.sh install` ou `update` avec une archive qui contient la CLI :

- [ ] `ls -l /usr/local/bin/neo /usr/local/bin/neo-cli` : `root:root 755` tous les deux ; `neo version` répond.
- [ ] Depuis root : `neo sessions list` montre les sessions de l'app (même base que `/var/lib/neo/neo.db`).
- [ ] Depuis un compte autorisé à `sudo -u neo` : `neo plugins list` répond ; depuis un compte sans ce droit : refus propre.
- [ ] Terminal séparé : `ps -o pid,tty,user -C neo-cli` montre un autre pseudo-terminal que celui de la session SSH.
- [ ] `Ctrl-C` interrompt un tour en cours et ne ferme pas la session SSH ; à l'invite il efface la ligne.
- [ ] `neo -q "bonjour" -Q | cat` : la réponse seule sur stdout (pas de pty collant en sortie).
- [ ] `neo plugins install owner/repo` puis `neo plugins list` ; le plugin apparaît dans l'app (`/api/dashboard/agent-plugins`) et n'est PAS actif tant qu'on ne l'a pas activé.
- [ ] Une clé d'API présente dans l'environnement de root ne fuit pas dans le processus : `sudo cat /proc/$(pgrep -n neo-cli)/environ | tr '\0' '\n'` ne montre que HOME, PATH, TERM, LANG, NEO_HOME.
- [ ] `install.sh uninstall` retire l'enveloppeur et `neo-cli` ; un autre `neo` posé avant n'est pas touché.
- [ ] Compilation croisée : `scripts/package-release.sh` (cargo-zigbuild + zig) produit `bin/neo` dans l'archive.
