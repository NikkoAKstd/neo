# Modèle de menace : dossiers de l'hôte accessibles aux outils

Date : 2026-11-19. Complète `threat-model-tools.md` (T2, T3, T5) et `threat-model-approvals.md`. Comportement aligné sur hermes-agent (l'agent voit les dossiers du poste), défaut prudent.

## Surface ajoutée
Des racines déclarées (`tools.roots` du serveur ET liste propre au démon) deviennent adressables par `@nom/chemin` (outils fichiers, `cwd` de `shell_exec` et `execute_code`), `/host/nom/...` et `@nom/...` (`/api/fs/*`), et par le `cwd` d'une session. Défaut : liste vide, rien d'exposé.

## Mitigations
| Risque | Mitigation | Test |
|---|---|---|
| L'agent s'ouvre un dossier | `tools.*` au plancher de l'outil `config` ; la liste du démon est un fichier root, hors de portée du serveur et des outils (propriétaire et droits vérifiés) | `config_roots.rs`, `host_roots.rs::r_the_roots_file_must_be_trusted` |
| Évasion (`..`, absolu, lien, montage) | `openat2` BENEATH + NO_MAGICLINKS + NO_XDEV + NO_SYMLINKS ; `..` replié avant ; racine ouverte une fois (descripteur) ; chemin canonique de la racine revérifié | `u_escapes_*`, `u_links_*` |
| Hard link, fifo, périphérique | refus (nombre de liens, type) | `r_hard_links_and_special_files_are_refused` |
| Fichiers sensibles | liste de refus du démon avant tout accès, lecture, écriture, listage, recherche, `cwd` ; insensible à la casse, noms normalisés | `u_every_ported_sensitive_case_*` |
| `ro` contourné | refus d'écriture dans le démon ; montage `ReadOnlyPaths=` ; le démon refuse de lancer une commande dans une racine `ro` dont le montage n'est pas en lecture seule ; le serveur refuse avant toute carte | `r_a_ro_root_*`, serveur `r_the_server_refuses_*` |
| Remplissage du disque | budget d'octets écrits par heure et par racine (quota du démon) | `r_writes_to_a_root_are_budgeted_*` |
| Chemin hôte dans journaux ou réponses | noms seuls partout ; erreurs à texte fixe ; `GET /api/fs/roots` sans chemin | `r_errors_never_name_a_host_path` |
| Désaccord serveur/démon | intersection, mode le plus strict ; le démon fait foi | serveur `r_server_and_daemon_disagreements_*` |
| Cartes d'approbation, plancher | inchangés : l'approbation voit le chemin virtuel ; le plancher refuse `.ssh`, `/etc/...` sans carte | `r_the_p2_floor_*`, `r_commands_and_scripts_*` |

## Résiduel accepté
1. **`shell_exec` et `execute_code` ne sont pas filtrés par la liste de refus** (comme upstream : « the terminal tool can still bypass ») : une commande lit ce que son uid lit, y compris `.env` d'une racine. Parades : cartes d'approbation, détection d'exfiltration, `InaccessiblePaths=` des chemins sensibles (exemple fourni).
2. Les racines sont visibles du démon entier : tout shell de toute session les voit (même uid), et tout appel d'outil fichier d'une session peut adresser n'importe quelle racine par le préfixe ; le `cwd` ne fait que choisir la base.
3. Liens symboliques jamais suivis (même internes) : `node_modules/.bin` illisible. Un fichier sensible lié sous un nom ordinaire (`.netrc -> dotfiles/netrc`) laisse `dotfiles/netrc` lisible (upstream le bloque par realpath).
4. Un fichier écrit change de propriétaire (`neo-tools`) ; son mode est conservé, les nouveaux sont en 0660.
5. Un `cwd` de session qui n'est pas une racine reste une étiquette ; sous-agents, cron et workers Kanban gardent leur espace de travail.
6. Une racine servie par le démon mais absente de `config.yaml` reste adressable par un préfixe explicite (non proposée) : le fichier de racines est de confiance (root).
7. Non vérifié sans systemd : `ProtectHome=tmpfs` + `BindPaths`, `os_readonly` d'un vrai montage ro, ACL (critères 23 à 25 sur le VPS).

## Dossier de partage (`--share-folder`)

Le serveur (`neo`) peut demander quels agents ont accès à un sous-dossier de `~/neo-share`. Il ne touche à aucun fichier : `neo-share` (`neo_tools::share`) tourne sous le compte de la personne, une demande par connexion, socket 0600 ouverte à `neo` seul (et `SO_PEERCRED`).

| Attaquant | Garde-fou | Effet résiduel |
|---|---|---|
| Serveur compromis | le service ne voit de `/home` que `~/neo-share` (`ProtectHome=tmpfs` + `BindPaths=`) ; un nom de dossier est un seul segment, jamais un lien ; l'agent doit avoir un compte | il peut ouvrir à un agent, ou fermer, ce qui est dans `~/neo-share` |
| Agent autorisé en écriture | droits posés par descripteurs, sans suivre de lien ; un lien dur est remplacé par une copie ; le démon ne voit que ce montage | il peut retirer à la personne l'accès à ce qu'il a créé (`chmod`) |
| Agent non autorisé | dossier en 0750, groupe `neo-share` ; chaque entrée fermée aux « autres » (`neo-share lock`, lancé par `neo-share-lock.path`) | les noms sont visibles ; un dossier déplacé est lisible jusqu'à ce que `lock` passe (quelques secondes) |

**Non vérifié sous systemd** : les unités `neo-share*`, les `BindPaths=` des démons, le groupe des démons. Les droits POSIX sont essayés sous de vrais comptes (`crates/tools/tests/share.rs`, en root).
