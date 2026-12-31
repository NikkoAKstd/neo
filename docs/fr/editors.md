# Neo dans un éditeur

`neo acp` parle l'[Agent Client Protocol](https://agentclientprotocol.com) (JSON-RPC sur stdin/stdout) : l'éditeur lance `neo` et lui envoie vos messages ; neo répond dans le panneau d'agent de l'éditeur. Pas de serveur, pas de port, et le même dossier de données que la CLI : modèles, skills, mémoire, profils, conversations.

## VS Code

![L'extension VS Code : le diff d'une modification avant l'accord](../assets/editors/vscode.png)

L'extension est dans [`editors/vscode`](../../editors/vscode/README.md) : panneau de chat, diffs natifs, « Send Selection to Neo » (`Ctrl+Alt+N`, `Cmd+Alt+N` sur un Mac), commandes `/`, historique (ouvrir ou supprimer une conversation), mode Matrix avec son avancement, questions à plusieurs choix ou en texte libre, et une notification quand un long tour finit alors que le panneau est caché.

Elle est sur le Visual Studio Marketplace : cherchez « Neo Agent » de `nikkoakstd` dans la vue Extensions, ou lancez `code --install-extension nikkoakstd.neo-vscode` ; VS Code la tient ensuite à jour.

Les éditeurs qui utilisent [Open VSX](https://open-vsx.org/extension/nikkoakstd/neo-vscode), comme VSCodium ou Cursor, la trouvent de la même façon dans leur vue Extensions.

Pour une préversion, ou un éditeur sans l'un ni l'autre, chaque release joint aussi `neo-vscode.vsix` :

```bash
gh release download -R NikkoAKstd/neo -p neo-vscode.vsix
code --install-extension neo-vscode.vsix
```

Depuis les sources : `cd editors/vscode && npm ci && mkdir -p ../../dist && npm run package`, puis `code --install-extension ../../dist/neo-vscode.vsix`. Si VS Code ne trouve pas `neo`, donnez son chemin dans le réglage `neo.command`.

## Zed, JetBrains et les autres

Il faut `neo` sur la machine et un modèle réglé (`neo setup`). Puis :

```bash
neo acp install zed          # ajoute Neo à ~/.config/zed/settings.json
neo acp install jetbrains    # ajoute Neo à ~/.jetbrains/acp.json
```

Seule l'entrée de neo est ajoutée ou remplacée : vos commentaires et le reste du fichier gardent leurs octets, et le fichier n'est pas touché s'il ne se lit pas. `--print` montre l'entrée sans rien écrire, `--file` désigne un autre fichier. Les options données avant `install` sont gardées : `neo acp -m rapide install zed`.

- **Zed** : panneau d'agent, `+`, Neo. Zed n'a plus d'extensions d'agent depuis sa version 1.5.0 : ce réglage est la voie prévue.
- **JetBrains** : AI Chat, liste des agents, Neo (ou « Add Custom Agent », qui ouvre le même fichier).
- **Neovim et autres clients ACP** : commande `neo`, arguments `["acp"]`.
- **Neo dans un sandbox Docker** : la commande est `sbx`, voir [`docs/fr/installation/docker-sandboxes.md`](installation/docker-sandboxes.md).

## Où l'agent travaille

| `neo acp --tools …` | Fichiers et commandes |
|---|---|
| `auto` (par défaut) | le démon d'outils s'il est activé (`tools.enabled`), sinon `editor` |
| `editor` (ou `local`) | le dossier ouvert dans l'éditeur, sur votre machine : marche sur un Mac, sans démon |
| `sandbox` | le démon d'outils seulement ; erreur s'il n'est pas activé |
| `none` | rien : la conversation seule |

En mode `editor`, l'agent a `read_file`, `list_dir`, `search_files`, `write_file`, `patch_file` et `shell_exec`, plus `web_search` (si un [fournisseur](config/web-and-screen.md#web--outils-web) est réglé), `web_fetch` (une carte par site), les sous-agents et le [mode Matrix](web/sub-agents.md#mode-matrix), les skills, la mémoire et la liste de tâches. Si la machine a un `python3`, il a aussi `execute_code`, pour des scripts qui appellent ces outils.

Le terminal peut travailler de la même façon, dans le dossier courant : [`neo --tools local`](cli.md#outils-sur-votre-machine---tools-local).

Les sous-agents travaillent **dans le même dossier**, en même temps. Celui qui s'apprête à écrire sur un fichier qu'un autre vient de changer est refusé et doit d'abord le relire, mais neo ne sépare pas leur travail : donnez-leur des fichiers distincts, ou gardez votre projet sous Git. Leurs commandes demandent votre accord comme celles de l'agent.

**Ce mode n'isole rien.** Une commande que vous approuvez tourne sous votre compte, avec vos fichiers et votre réseau. Ce qui vous protège :

- la même politique d'approbation que partout (`approvals.*`, plancher compris) : par défaut, une carte pour chaque écriture, chaque commande et chaque script ; les outils qu'un script appelle demandent à leur tour, mais ce qu'il fait lui-même (un fichier qu'il ouvre, un programme qu'il lance) ne redemande pas : lisez-le avant d'approuver ;
- les outils de fichiers ne sortent pas du dossier ouvert, liens symboliques suivis, et refusent les fichiers d'identifiants (`.env`, clés, `.git/config`…) ;
- les commandes et les scripts ne reçoivent ni les clés des modèles ni les variables `NEO_*`, quand c'est neo qui les lance. Dans le terminal de l'éditeur, elles ont l'environnement de l'éditeur. Une commande peut quand même lire les fichiers que votre compte peut lire, `~/.neo/.env` compris ;
- un script est arrêté au bout de 5 minutes de travail propre, avec ce qu'il a lancé.

## Ce que montre l'éditeur

- **Diffs** : la carte d'une modification montre le diff avant l'accord. Si l'éditeur sait lire et écrire (`fs`), neo voit votre texte non enregistré et écrit dans son tampon ; sinon il passe par le disque.
- **Terminal** : si l'éditeur en offre un, la commande y tourne et s'y suit ; sinon neo la lance.
- **Modes** : *Default* (une carte par action), *Accept edits* (les modifications de fichiers passent sans carte, pas les commandes), *Plan* (lecture seule jusqu'à l'accord sur un plan).
- **Réglages** : modèle, effort de raisonnement et mode Matrix (ci-dessous).
- **Commandes `/`** : `/review`, `/init`, `/matrix`, `/fast`, `/compact`, `/context`, `/usage`, `/status`, `/btw`, `/title`, `/retry`, `/yolo`, `/permissions`, `/skills`, `/agents`, `/mcp`, `/memory`, `/learn`, `/doctor`, et celles des skills activés.
- **Conversations** : l'historique de l'éditeur liste celles du dossier ; en rouvrir une la rejoue. Elles sont aussi dans la CLI et la WebUI. En supprimer une dans l'éditeur la supprime partout.
- **Images** : quand `routing.vision` nomme un modèle qui voit (`supports_vision: true`).
- La liste de tâches de l'agent devient le plan de l'éditeur ; le contexte utilisé s'affiche si l'éditeur le montre.

Sans clé pour le modèle, l'éditeur propose de lancer la configuration (`neo acp --setup`), s'il sait ouvrir un terminal pour cela ; sinon il affiche l'erreur.

- **Sous-agents** : le tour reste ouvert pendant qu'ils travaillent, puis neo répond avec leur synthèse. Un rapport qui arrive pour une conversation que vous avez fermée y est conservé. En mode `editor`, fermer la conversation les arrête.
- **Mode Matrix** (sauf si `delegation.fan_out.enabled` est désactivé) : l'interrupteur du panneau VS Code, le réglage *Matrix mode* dans les autres éditeurs, `/matrix`, ou « mode Matrix » écrit dans un message. L'avancement de chaque dispersion est un appel d'outil, mis à jour à mesure que les agents finissent ; le panneau VS Code dessine un carré par agent. Arrêter le tour arrête l'attente, pas les agents déjà lancés.
- **Questions** : l'extension VS Code accepte le texte libre et plusieurs choix. Les autres éditeurs n'offrent qu'un choix unique parmi ceux proposés ; neo pose les autres questions dans sa réponse.
- **Approbations** : neo attend votre réponse aussi longtemps que `tools.approval_timeout_s` (voir [`tools`](config/tools.md#tools--outils-isolés)).

Limites : les serveurs MCP de l'éditeur ne sont pas repris (déclarez-les dans neo) ; pas d'audio.

## Registre ACP

Zed et JetBrains installent aussi des agents depuis le [registre ACP](https://agentclientprotocol.com/registry). `scripts/acp-registry.py DOSSIER` écrit la fiche de neo (`agent.json`, avec les sommes de contrôle des archives, et l'icône) à partir des archives d'une release. Neo n'y est **pas** publié : le registre demande un dépôt et des archives publics, et une pull request ouverte par vous.
