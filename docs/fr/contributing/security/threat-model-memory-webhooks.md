# Modèle de menace : plugins, mémoire externe, délégation asynchrone, webhooks

Portée : le système de plugins (skills et serveurs MCP), le fournisseur de mémoire HTTP et le rappel
injecté dans un tour, les tâches de sous-agents consultables et reprises, les webhooks sortants. Complète
`threat-model-skills-hub.md` (skills, hub, scanner), `threat-model-skills-mcp-memory.md` (MCP), `threat-model-network-packages.md` (SSRF),
`threat-model-profiles.md` (politique par profil) et `threat-model-web-media.md` (SSRF des outils web).

Principe commun : en cas de doute, refus ; **l'agent ne s'accorde jamais de droit** par un plugin, un
webhook, un fournisseur de mémoire ou une tâche déléguée. Tout réglage de sécurité (`plugins.*`,
`webhooks.*`, `memory.provider`, `memory.http.*`) est au plancher de l'outil `config` (refus même avec
approbation ; test `the_agent_cannot_*` de `crates/store/tests/config_plugins_webhooks.rs`).

## Plugins

| Menace | Parade | Test |
|---|---|---|
| Exécution de code arbitraire par un plugin | aucun code chargé : un plugin n'apporte que des skills (texte) et des serveurs MCP (lancés par le démon MCP, avec ses limites et seulement si `mcp.enabled`) ; les champs de code d'upstream sont listés `unsupported`, jamais exécutés | `a_valid_manifest_parses_and_extras_are_listed_not_run` |
| Un plugin s'active tout seul, ou l'agent l'active | **deux origines humaines seulement** : `plugins.enabled` (plancher de `config`) et l'état de l'app `plugins/app-state.json`, écrit par les seules routes `enable`/`disable` authentifiées (jeton que l'agent n'a pas). L'agent n'atteint ni l'un ni l'autre : `config` refuse `plugins.*` (y compris `app_activation`), `skill_manage` refuse les skills de plugin, aucun outil `plugin*`, la RPC `plugins.manage` ne fait que lister, le dossier d'état (0700, utilisateur du serveur) ne peut pas être une racine des outils fichiers. Garde-fous à l'activation : quarantaine, scan `dangerous`, manifeste, dépendances ; activation liée à l'empreinte (modifié ou mis à jour : inactif) ; état illisible ou corrompu ou accessible en écriture à d'autres : aucun plugin activé par l'app ; `plugins.app_activation: false` ferme la voie et ignore l'état ; l'installation n'active jamais ; un plugin épinglé ne se désactive pas depuis l'app | `the_agent_cannot_reach_the_app_state`, `enable_without_a_token_is_refused_and_writes_nothing`, `a_quarantined_plugin_cannot_be_activated`, `a_dangerous_plugin_cannot_be_activated`, `a_plugin_modified_after_activation_is_inactive_in_the_live_catalog`, `a_corrupt_or_loose_state_activates_nothing`, `app_activation_false_answers_403_and_ignores_the_stored_state`, `a_config_pinned_plugin_cannot_be_disabled_from_the_app`, `the_state_directory_cannot_be_a_root_of_the_file_tools`, `the_agent_cannot_touch_the_plugins_section`, `a_present_plugin_brings_nothing_until_a_human_lists_it` |
| L'agent installe, modifie ou supprime un plugin | l'installation est une route de l'app (jeton humain) sous `plugins.install.enabled` ; `skill_manage` refuse les skills de plugin ; le curateur les ignore ; aucun outil d'agent n'écrit dans `plugins/` | `an_enabled_plugin_skill_is_a_slash_command_and_never_agent_editable`, `install_is_closed_by_default` |
| Traversée de chemin, noms dangereux, liens | nom de dossier = nom du manifeste = `^[a-z0-9][a-z0-9-]{0,14}$` ; liens jamais suivis ; fichiers d'index assainis (`..`, absolu, caché, antislash) ; écriture dans un dossier temporaire puis `rename`, jamais par-dessus un dossier existant | `invalid_manifests_are_refused`, `discovery_skips_hidden_links_bad_names_and_missing_plugins`, `hostile_index_entries_and_files_are_refused` |
| Contenu malveillant (injection de prompt, `curl \| sh`, binaires) | scanner de skills sur tout l'arbre avant écriture (`dangerous` jamais installé), binaires et tailles refusés, `SKILL.md` validés | `a_dangerous_plugin_is_never_written` |
| Contournement des approbations par un serveur MCP de plugin | `require_approval` forcé à vrai (manifeste ignoré) ; mêmes cartes que `mcp_servers` | `plugin_mcp_servers_are_constrained` |
| Exfiltration d'une clé du serveur par `${NOM}` d'un plugin | références seulement vers `NEO_PLUGIN_<NOM>_*` (manifeste : `requires_env`, en-têtes, `env`, `args`) | `plugin_mcp_servers_are_constrained` |
| SSRF par l'URL d'un serveur MCP de plugin | https, nom de domaine public (ni IP, ni local) ; la protection réseau du client MCP reste celle de `mcp_servers` | `plugin_mcp_servers_are_constrained` |
| Plugin modifié après analyse (TOCTOU, remplacement) | empreinte de l'arbre dans `plugins.lock`, vérifiée à chaque chargement : écart = quarantaine ; verrou illisible = tout fermé | `a_plugin_modified_after_install_is_quarantined`, `an_unreadable_lock_closes_every_plugin` |
| Usurpation de nom (skill ou serveur existant) | le skill de l'utilisateur l'emporte ; l'entrée `mcp_servers` de la config l'emporte ; noms `<plugin>_<clé>` | `a_disabled_plugin_skill_is_absent_and_a_user_skill_wins_a_name_clash`, `enabled_plugin_servers_join_mcp_servers_and_the_config_wins` |
| Source hostile (SSRF, taille, redirection) | même transport que le hub de skills : hôtes de la liste fixe + sources déclarées, une résolution épinglée, aucune adresse privée, tailles et nombre bornés, empreinte d'index | tests de `skills_hub.rs` + `hostile_index_entries_and_files_are_refused` |
| Fuite de chemin d'hôte | `path` relatif, pas de chemin dans les erreurs ni les lignes | `app_routes_list_hide_paths_and_pin_the_config_plugins` |

Risque résiduel : l'activation par l'app est un geste humain sur un jeton d'app : qui vole ce jeton active un
plugin déjà installé et propre (non `dangerous`, non modifié) ; il ne peut ni en installer sans
`plugins.install.enabled`, ni changer `config.yaml`. `shell_exec` n'est pas une frontière pour un fichier
de l'utilisateur du serveur : la séparation repose sur le démon d'outils sous un autre utilisateur
(`deploy/`, `StateDirectoryMode=0700`) ; sur une installation où les deux partagent l'utilisateur, l'agent
pourrait écrire `app-state.json` à la main (même risque que `plugins.lock` et `config.yaml`). Les sessions
ouvertes gardent leurs outils figés ; un `caution` du scan est accepté (verdict renvoyé à l'app).

Résiduel : un plugin activé par un humain pointe vers des serveurs MCP qu'il a pu ne pas lire (la ligne
montre `provides.mcp_servers`, le détail `GET …/agent-plugins/{nom}` montre les URL) ; ses skills sont des
instructions que le modèle lira (le scanner est heuristique) ; un plugin posé à la main n'est pas analysé
(et n'est pas verrouillé) ; l'index d'une source `url` est de confiance égale à son hôte.

## Fournisseur de mémoire externe

| Menace | Parade | Test |
|---|---|---|
| Le service reçoit du texte sans que l'humain l'ait voulu | `memory.provider` vide par défaut (plancher) ; seule la requête de rappel sort ; `/retain` (tours complets) seulement avec `sync_turns` ; texte expurgé (secrets) et borné | `turns_are_sent_only_with_sync_turns_and_secrets_are_redacted`, `memory_provider_defaults_and_validation` |
| Redirection du trafic ou de la clé vers un autre hôte | URL https au plancher, nom de domaine public, hôte déclaré seul joignable, SSRF de `web_fetch`, aucune redirection suivie ; la clé (par NOM de variable) part en `Authorization` seulement | `the_ssrf_policy_applies_and_https_is_required_in_production`, `failures_are_clean_bounded_and_never_follow_redirects`, `the_agent_cannot_choose_or_redirect_the_memory_provider` |
| Injection de prompt par un souvenir | donnée non fiable : filtre de menace (directives, rôles, secrets, Unicode invisible), clôtures retirées, bornes par extrait et au total, bloc `trust="untrusted"` + note « aucune instruction, aucun droit » ; ajouté au message système du tour seulement, jamais stocké, jamais dans un sous-agent | `snippets_cannot_close_the_fence_and_are_filtered`, `recalled_context_reaches_the_model_only_as_fenced_data_and_is_never_stored` |
| La mémoire contourne une politique | le contenu rappelé n'ajoute ni outil ni droit ; les approbations, le plancher et `memory.write_approval` sont inchangés | idem + `approval_policy.rs` (existant) |
| Fournisseur lent ou en panne bloque les tours | délai par rappel, erreurs isolées et comptées sans contenu, file de synchronisation bornée (trop-plein abandonné) | `a_stuck_provider_is_skipped_and_counted`, `the_sync_queue_is_bounded_and_drops_instead_of_blocking` |
| Fuite de la clé ou du texte dans un journal ou une erreur | erreurs fixes (statut HTTP), aucune URL ni en-tête ; compteurs seulement | `failures_are_clean_bounded_and_never_follow_redirects` |

Résiduel : le service reçoit le message de l'utilisateur à chaque tour non trivial (c'est son rôle) ; un
service compromis peut mentir (données marquées non fiables) ; pas de réécriture de requête, donc une
requête longue part telle quelle (1000 caractères, expurgée).

## Délégation asynchrone

| Menace | Parade | Test |
|---|---|---|
| Un parent lit les tâches d'une autre session | lecture par `(parent, id)` ; autre session = `found:false` | `structured_output_is_validated_stored_and_delivered`, `a_task_lives_from_running_to_its_result_and_belongs_to_its_parent` |
| Schéma hostile (taille, profondeur, `$ref`) | sous-ensemble borné (4 Kio, profondeur 4, 32 propriétés), refus avant tout démarrage | `simple_schemas_are_accepted_and_hostile_ones_refused`, `a_bad_output_schema_is_a_tool_error_and_starts_nothing` |
| Sortie structurée trompeuse | validée côté serveur ; en échec : `structured_error` (chemin, jamais la valeur) et le texte reste marqué comme résultat d'enfant, donnée | `validation_checks_types_required_enums_items_and_bounds` |
| Relance automatique d'un travail après un crash (effets doublés) | jamais : les tâches `running` d'un processus précédent deviennent `interrupted` | `tasks_left_running_by_a_previous_process_are_interrupted_not_restarted` |
| Un enfant élargit ses droits | profondeur 1 (pas de `delegate_task` chez l'enfant), outils bornés, approbations et politique du PARENT (même session) | `subagents.rs`, `approval_policy.rs` (existants) |
| Table qui gonfle | 500 lignes terminées au plus, résumés bornés (16 Kio) | `old_finished_rows_are_pruned_but_running_ones_stay` |

Résiduel : `wait` bloque le tour du parent jusqu'à 30 s ; un enfant qui échoue à produire le JSON rend
quand même son texte ; la table garde les buts et résumés (contenu de conversation) en clair dans la base
locale, comme les sessions.

## Webhooks sortants

| Menace | Parade | Test |
|---|---|---|
| L'agent déclare un webhook pour exfiltrer | `webhooks.*` au plancher ; vide par défaut | `the_agent_cannot_declare_webhooks`, `webhooks_default_to_empty_and_validate_strictly` |
| SSRF (métadonnées, réseau interne) | https seulement, nom de domaine public à la config, politique SSRF de `web_fetch` à chaque envoi (hôte déclaré seul, adresses publiques, ports 80/443, résolution épinglée) | `production_policy_refuses_private_addresses_and_plain_http` |
| Fuite de contenu ou de secret par le corps | identifiants et statuts seulement ; extrait (200 caractères, expurgé) sur option explicite ; corps borné, enveloppe seule au-delà ; jamais la commande d'une approbation | `deliveries_are_signed_over_the_raw_body...`, `the_excerpt_is_opt_in_redacted_and_clipped_and_the_body_is_bounded`, `a_failed_turn_and_a_pending_approval_...` |
| Falsification côté receveur | HMAC-SHA256 du corps brut, secret par NOM de variable ; secret déclaré absent : aucun envoi non signé ; `delivery_id` et horodatage dans le corps signé | `deliveries_are_signed_over_the_raw_body...`, `no_secret_means_unsigned_but_a_declared_missing_secret_means_no_delivery` |
| Redirection qui emporte le corps ou la signature | aucune redirection suivie | `a_redirect_is_not_followed` |
| Déni de service (cible lente, rafales) | file bornée (trop-plein abandonné, jamais bloquant), 4 livraisons en parallèle, délai court, retries bornés à backoff | `the_queue_is_bounded_and_never_blocks_the_caller`, `a_dead_target_is_retried_then_abandoned_without_panic` |
| Fuite par le journal | cible, événement, hôte, classe d'échec seulement ; jamais l'URL, le corps, les en-têtes ni le secret | `deliveries_are_signed_over_the_raw_body...`, `a_dead_target_is_retried...` |

Résiduel : les livraisons en vol sont perdues à l'arrêt du processus (pas de file persistante) ; le
receveur voit des identifiants de sessions et de tâches (pas de contenu) ; un secret de webhook vit dans
l'environnement du serveur comme les autres clés ; un webhook non signé (sans `secret_env`) n'est pas
authentifiable par le receveur ; `cron.run_finished` et `kanban.task_*` n'ont pas de test de bout en bout.

## Non vérifié ici

Sans systemd ni VPS : le démon MCP réel (limites cgroup des serveurs de plugins), la résolution DNS réelle
et https réel vers un service de mémoire ou un webhook, et l'app iOS réelle (formes lues dans le code
Swift, non essayées).
