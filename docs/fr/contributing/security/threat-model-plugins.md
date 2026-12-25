# Modèle de menace : plugins (installation, mises à jour, hooks, code hors-processus)

Portée : le système de plugins porté d'upstream (`crates/plugins`, sous-commande `neo plugins`), de la découverte à
l'installation depuis Git, aux mises à jour, au catalogue, aux hooks et, plus tard, aux plugins à code hors-processus
(niveau 2). Complète `threat-model-memory-webhooks.md` (plugins : skills et serveurs MCP, sans code), `threat-model-skills-hub.md` (skills,
scanner), `threat-model-mcp-client.md` et `threat-model-secrets-hooks.md` (MCP, hooks d'événements).

**Ce document est le plus sensible du projet** : un plugin est du code et des instructions écrits par un tiers, qu'un humain
choisit d'installer puis d'activer. Une ligne marquée *(non implémenté)* décrit une exigence pour un code qui n'existe pas encore.

## Principes non négociables

1. **Rien ne s'exécute sans activation humaine explicite.** Installer n'active jamais (sauf `--enable` demandé par l'humain).
   `plugins.disabled` gagne toujours. L'agent n'installe, n'active, ne désactive ni ne retire aucun plugin : la section
   `plugins` est au plancher de l'outil `config`, aucun outil d'agent n'écrit dans `plugins/`.
2. **Échec fermé.** Verdict `dangerous` : jamais installé, même avec `--force`. Contexte non interactif : refus pour toute
   question (consentement, `caution`, écrasement). Enregistrement d'installation illisible : on s'arrête, on ne devine pas.
3. **Le contenu d'un dépôt est un adversaire.** Tout ce qui vient du clone (manifest, noms, chemins, liens, tailles, hooks Git)
   est validé avant d'être utilisé ; rien du clone n'est exécuté par l'installation.
4. **Publication atomique et réversible.** Le plugin est cloné et analysé dans un dossier temporaire du même volume, puis
   publié par `rename` ; un échec à n'importe quelle étape laisse l'ancien plugin et l'ancien enregistrement intacts.
5. **Les secrets restent dans `.env`**, jamais dans `config.yaml`, jamais dans les enregistrements d'installation, les messages
   d'erreur ou les journaux (identifiants d'URL expurgés).
6. **Le code tiers (niveau 2) ne tourne jamais dans le processus du serveur ou de la CLI** : seulement dans le démon d'outils
   isolé, derrière les cartes d'approbation *(non implémenté : aucun code de plugin ne tourne)*.

## Acteurs et frontières

| Acteur | Confiance | Ce qu'il contrôle |
|---|---|---|
| L'humain (CLI, jeton de l'app) | total sur sa machine | quoi installer, quoi activer, `--force`, `--ref`, l'adresse du catalogue |
| L'agent (modèle) | aucune pour la configuration | ne touche ni `plugins.*` ni `plugins/` ; peut seulement subir les skills/serveurs d'un plugin ACTIVÉ |
| Auteur du plugin / du dépôt Git | hostile par défaut | tout le contenu du dépôt, ses tags et branches, son `plugin.yaml`, ses hooks Git |
| Hôte Git, catalogue (site de Nous par défaut) | non fiable | réponses réseau : peuvent mentir, redirect, ralentir, grossir |
| Autres utilisateurs du système | non fiables | peuvent lire `plugins/` si les droits sont lâches |

## Installation depuis Git

| Menace | Parade | Test |
|---|---|---|
| Hook Git, filtre, `fsmonitor`, alias ou configuration du dépôt cloné qui exécute du code pendant le clone ou le checkout | environnement Git isolé : config globale et système vides (`GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_NOSYSTEM`), `core.hooksPath` vers le vide, `core.fsmonitor` et `protocol.ext.allow` coupés, pas de sous-modules, gabarits de dépôt vides, pas de pager ni d'éditeur | `git::the_git_environment_is_isolated_from_user_and_repo_config` |
| Git qui demande un mot de passe et bloque, ou ssh qui ouvre `/dev/tty` | `GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=Never`, ssh en `BatchMode`, entrée standard fermée ; délai (`plugins.clone_timeout_seconds`, 300 s par défaut, 1 h au plus) sur CHAQUE étape réseau | `git::a_slow_git_step_is_killed_after_the_timeout`, `git::git_never_waits_for_input` |
| Identifiants dans l'URL qui fuient dans l'enregistrement, `.git/config`, les erreurs | URL « canonique » sans identifiants, requête ni fragment ; `origin` réécrit après le clone ; sortie de Git expurgée | `source::canonical_source_never_persists_http_credentials`, `git::the_cloned_origin_never_keeps_credentials`, `git::git_errors_never_echo_source_credentials` |
| Source qui bouge entre l'examen et l'installation (branche déplacée, étiquette annotée) | `--ref` exige un SHA complet de 40 hexadécimaux ; le HEAD obtenu doit être EXACTEMENT ce commit (étiquette annotée pelée) ; un épinglage mémorisé est repris à la réinstallation, ne se déplace que par un `--ref` explicite | `install::an_exact_ref_installs_the_old_commit_and_normalizes_uppercase`, `install::an_invalid_ref_is_rejected_before_any_install_state`, `install::a_pin_is_retained_on_reinstall_even_after_manual_removal_and_only_a_new_ref_moves_it`, `git::the_checked_out_head_must_be_exactly_the_requested_commit`, `git::an_annotated_tag_pin_installs_at_its_commit`, `source::only_a_full_commit_sha_is_an_exact_revision` |
| Traversée par `#sous-dossier`, `..`, chemin absolu ou lien | sous-dossier résolu et contenu dans le clone ; clone partiel et checkout parcimonieux limités à ce dossier | `source::a_valid_nested_subdir_resolves_and_traversal_is_refused`, `source::a_symlink_cannot_carry_the_subdirectory_out_of_the_clone`, `git::a_subdirectory_clone_materialises_only_that_directory`, `install::a_subdirectory_install_ships_only_that_subdirectory_and_records_its_identity` |
| Nom de plugin hostile (`..`, `/`, `\`, racine du dossier des plugins, lien existant) | `sanitize_plugin_name` : une cible strictement SOUS le dossier des plugins ; un emplacement déjà lien est refusé | `source::sanitize_*`, `install::a_manifest_name_pointing_at_the_plugins_root_or_outside_is_refused`, `install::a_linked_plugin_slot_is_refused_without_touching_what_it_points_to` |
| Liens symboliques dans l'arbre cloné (lecture d'un fichier hors plugin, écrasement) | tout lien est refusé, partout (hors `.git`) avant toute publication | `install::a_symlink_anywhere_in_the_tree_is_refused` |
| Arbre énorme (disque, mémoire, analyse) | plafonds sur le nombre de fichiers, la taille totale et la taille d'un fichier avant publication | `install::an_oversized_tree_is_refused` |
| Fichier illisible une fois publié (plugin ignoré à jamais) | l'arbre est relu avant publication ; refus nommant le correctif | `install::an_unreadable_file_is_repaired_or_refused_before_publication` |
| Manifest qui exige une version future | `manifest_version` > supporté : refus ; `requires_neo` non satisfait : refus | `install::manifest_versions_are_gated` |
| Contenu malveillant (scan) | analyse de TOUT l'arbre avant publication ; `dangerous` jamais installé ; `caution` demande (jamais en non interactif sans `--force`) ; l'analyse est celle du hub de skills (mêmes verdicts, motifs propres aux skills) ; *l'analyseur propre aux plugins (`plugin-guard-v12`) n'est pas implémenté* | `install::a_dangerous_tree_is_never_published_even_with_force_and_consent`, `install::the_scanner_sees_every_file_of_the_tree`, `crates/cli/tests/plugins_install.rs`, `install::a_caution_tree_needs_consent` |
| Plugin rappelé du catalogue (liste de rappel) | interface prête (`RemovalCheck`) ; *liste non implémentée* ; `--allow-removed` est journalisé dans l'enregistrement | `install::a_removed_plugin_is_refused_unless_explicitly_allowed_and_the_bypass_is_recorded` |
| Écrasement d'un plugin existant ou de ses fichiers d'utilisateur | refus sans `--force` ; avec `--force`, l'ancien arbre est mis de côté, puis CONSERVÉ dans `plugins-backup/<nom>-<rév>` (hors du dossier des plugins) seulement après le succès complet de la publication et de l'enregistrement ; un échec le restaure ; un plugin épinglé ne bouge que par `--ref` | `install::an_existing_plugin_needs_force`, `install::a_failed_force_reinstall_keeps_the_existing_plugin_and_record` |
| Dossiers de travail laissés par un arrêt brutal pris pour des plugins | `plugins/.neo-install-*` et `.neo-replaced-*` sont créés puis supprimés quoi qu'il arrive, et ignorés par la découverte | `discovery::installer_scratch_directories_are_never_plugins` |
| Course entre deux installations | verrou de fichier par plugin et sur l'enregistrement ; relecture de l'enregistrement sous verrou (aucun enregistrement perdu) | `install::concurrent_installs_keep_every_record` |
| Enregistrement d'installation corrompu ou usurpé | écriture atomique 0600 ; un enregistrement mal formé arrête l'opération ; la provenance (source, SHA) vit HORS de l'arbre du plugin : un dépôt ne peut pas la forger | `install::a_malformed_install_record_stops_the_install`, `install::a_failed_record_write_rolls_a_new_install_back`, `install::a_failed_record_write_restores_the_replaced_plugin` |
| `update_url` du manifest redirige les mises à jour vers un hôte du dépôt | seulement `https://` ; copié dans l'enregistrement à l'installation ; une divergence ultérieure est « à corriger » et seul `trust-update-url` la déplace *(non implémenté)* | `install::update_urls_must_be_https_and_are_saved_in_the_record` |
| `requires_env` : invite qui fait saisir un secret à l'écran ou l'écrit au mauvais endroit | **aucune invite** : les variables manquantes sont seulement listées avec le chemin de `.env` (une saisie en clair d'un secret dans un terminal n'a pas sa place) ; rien n'est écrit | `crates/cli/tests/plugins_install.rs::missing_environment_variables_are_listed_not_prompted` |
| Dépendances Python déclarées | jamais installées (neo n'a pas d'environnement Python) ; `--no-deps`/`--yes-deps` acceptés pour compatibilité, sans effet, dit à l'écran | `crates/cli/tests/plugins_install.rs` |
| Installation par un autre canal que l'humain (REST, RPC, agent) | jeton humain, `plugins.install.enabled` (`false` par défaut) et sources déclarées par l'hôte ; `file://` et `http://` refusés ; voir `crates/server/src/plugins/marketplace.rs` | tests du même fichier |
| `file://` et `http://` (acceptés par upstream) | autorisés SEULEMENT par la CLI, avec avertissement ; refusés sur toute surface distante | `source::insecure_schemes_are_flagged` |

## Activation, consentement, kill-list

| Menace | Parade | Test |
|---|---|---|
| Plugin actif par contradiction de configuration | `plugins.disabled` gagne ; le chargeur signale la contradiction | `gate::plugin_in_both_lists_warns_instead_of_silent_debug_skip` |
| Plugin du dossier de projet qui s'exécute à l'ouverture d'un dépôt hostile | dossier de projet jamais scruté sans `NEO_ENABLE_PROJECT_PLUGINS` | `discovery::collect_follows_bundled_user_project_order_and_project_is_opt_in` |
| Imposteur : un plugin utilisateur usurpe la clé d'un plugin fourni | règle de l'imposteur (dossier homonyme exigé) | `discovery::impostor_dir_cannot_claim_a_bundled_key_but_a_same_named_copy_overrides` |
| Capacités accordées sans consentement | déclaration ≠ autorisation ; état illisible = non accordé ; l'activation n'accorde rien | `capstate::*`, `crates/cli/tests/plugins.rs` |
| Consentement obtenu puis plugin qui change de déclarations | hash de l'ensemble déclaré ; tout ajout est à re-consentir | `capstate::the_consent_hash_detects_a_changed_declaration_and_fails_closed_when_corrupt` |

## Catalogue

Source par défaut : le site de Nous, adresse configurable et jamais modifiable par l'agent. Données
non fiables : https seulement, 16 Mio au plus, entrées validées une à une, SHA de 40 hexadécimaux exigé pour tout ce qui
s'installe depuis le catalogue, cache à durée de vie de 6 h. Hors ligne : catalogue vide, l'installation par URL Git reste
possible. **Dépendance d'exécution à un site tiers, pour des données seulement.** Le contenu du catalogue est de confiance
égale à son hôte : une entrée épinglée à un SHA protège contre un dépôt qui bouge, pas contre un catalogue qui ment ; le scan et
l'activation humaine restent les barrières.

## Hooks

Hooks shell déclaratifs : consentement par hook (`shell-hooks-allowlist.json`), exécutés dans le démon d'outils isolé, jamais
dans le serveur. Webhooks sortants signés (HMAC) : voir `threat-model-memory-webhooks.md`. `pre_tool_call` échoue fermé.

## Plugins à code hors-processus, niveau 2 *(non implémenté)*

Un hôte enfant par profil, JSON-RPC sur stdio, lancé par le démon d'outils isolé (utilisateur dédié, cgroups, réseau borné),
avec cartes d'approbation ; délais de chargement et de hook ; budget de redémarrage 3 fois en 600 s ; déchargement inverse.
Jamais d'exécution dans le processus du serveur ou de la CLI. Pas de niveau 3 : aucun interpréteur Python, aucun pont vers
l'hôte d'upstream.

## Risques résiduels (assumés)

- Un humain qui installe PUIS active un plugin lui fait confiance : le scan est heuristique, un `caution` accepté ou un code
  non détecté s'exécutera (niveau 2) ou donnera des instructions au modèle (skills). Consentement, pas bac à sable.
- Un dépôt peut changer APRÈS l'installation : seules une réinstallation le re-scanne ; un plugin épinglé ne bouge pas.
- Sur une installation où le serveur et le démon d'outils partagent le même utilisateur Unix, l'agent pourrait écrire dans
  `plugins/` à la main (même résiduel que `config.yaml` et `plugins.lock`, voir `threat-model-memory-webhooks.md`).
- Pas de dépôts privés (pas de repli sur un jeton) ; un `git` malveillant dans le `PATH` est hors périmètre.
