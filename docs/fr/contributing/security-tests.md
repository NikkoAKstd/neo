# Tests de non-régression de sécurité

Chaque menace ci-dessous a un test qui échoue quand la frontière cède. **Ce tableau est la liste** : `scripts/security-tests.mjs` le lit pour savoir quoi lancer, et refuse un test qui n'existe plus.

```sh
node scripts/security-tests.mjs --check      # chaque test existe, dans les deux langues
node scripts/security-tests.mjs --run fast   # quelques minutes
node scripts/security-tests.mjs --run all    # avec ceux qui demandent des espaces de noms, chaque semaine et avant une release
```

Ils passent tous à chaque pull request, avec les autres tests ; le contrôle `security` dit ce qu'ils sont devenus.

Ce qu'ils ont en commun :

- **Le modèle n'est pas une frontière.** Le plancher et les cartes sont vérifiés avec un modèle qui fait tout ce qu'une page hostile demande.
- **Les deux côtés sont vérifiés** : ce qui doit être refusé, et ce qui doit continuer de marcher.
- **Rien à l'extérieur** : hôtes, fichiers, comptes et identifiants inventés ; pas de réseau, pas de port fixe, pas d'ordre entre les tests.
- Un échec dit quelle **frontière** a cédé et dans quel **composant**.

Ces tests ne prouvent pas que neo est invulnérable. Ils complètent les [modèles de menace](security/README.md), `scripts/verify-isolation.sh`, qui vérifie un serveur installé, et le signalement privé (`SECURITY.md`).

## Fichiers et dossiers

| Menace | Ce qui est vérifié | Test | Série |
|---|---|---|---|
| Sortie d'un espace de travail par le chemin | `..` et chemins absolus refusés ; `..` interne accepté | `tools/files_confinement::dotdot_out_of_the_workspace_is_refused`<br>`tools/files_confinement::absolute_paths_are_refused`<br>`tools/files_confinement::inner_dotdot_and_inner_symlinks_that_stay_inside_work` | fast |
| Liens et fichiers spéciaux | liens symboliques sortants, liens durs, périphériques refusés ; liens internes acceptés | `tools/files_confinement::symlinks_leaving_the_workspace_are_refused`<br>`tools/files_confinement::hard_links_are_refused`<br>`tools/files_confinement::special_files_are_refused` | fast |
| Course entre la vérification et l'usage | un dossier échangé contre un lien ne laisse sortir aucune écriture | `tools/files_confinement::workspace_replaced_by_symlink_race_never_escapes` | fast |
| Dossiers du serveur | sorties, racines inconnues, chemins système et secrets refusés, sans carte | `server/host_roots::u_escapes_and_unknown_roots_are_refused_by_the_server_too`<br>`server/host_roots::the_floor_still_refuses_system_and_secret_paths_without_a_card` | fast |
| Commandes confinées | une commande a son dossier et rien d'autre | `tools/sandbox::a_confined_command_has_its_folder_and_nothing_else` | slow |

## Entre comptes et entre agents

| Menace | Ce qui est vérifié | Test | Série |
|---|---|---|---|
| Conversation d'autrui | chaque méthode et chaque liste, pour deux personnes et un administrateur | `server/tenant_isolation::no_method_opens_the_conversation_of_someone_else`<br>`server/tenant_isolation::no_list_or_aggregate_shows_the_conversation_of_someone_else`<br>`server/tenant_isolation::an_identifier_alone_opens_nothing` | fast |
| Nouvelle route sans propriétaire | une route que personne n'a classée fait échouer la CI | `server/tenant_isolation::every_rest_route_has_a_declared_scope` | fast |
| Identifiants encodés | `%31` pour `1` est jugé comme `1` | `server/governance::a_percent_encoded_session_id_does_not_bypass_isolation` | fast |
| Fichiers d'autrui | l'espace de travail d'un autre login n'existe pas pour celui-ci | `server/governance::another_logins_workspace_is_out_of_reach_of_the_file_routes` | fast |
| Mémoire | ce qui est retenu sur une personne n'atteint personne d'autre ; un délimiteur forgé reste une donnée | `server/enterprise_memory::what_is_known_of_a_person_only_comes_back_to_them`<br>`extensions/memory_store::forged_block_delimiter_cannot_escape` | fast |

## Réseau

| Menace | Ce qui est vérifié | Test | Série |
|---|---|---|---|
| Adresses internes (SSRF) | loopback, privées, link-local, métadonnées, tailnet (100.64.0.0/10) et formes numériques refusées ; publiques acceptées | `tools/ssrf::refused_addresses`<br>`tools/ssrf::numeric_host_forms_are_refused`<br>`tools/ssrf::accepted_addresses` | fast |
| Noms qui se résolvent à l'intérieur | refusés avant toute connexion, même avec une seule mauvaise adresse parmi d'autres | `tools/web_fetch::resolution_to_a_forbidden_address_is_refused_without_connecting`<br>`tools/web_fetch::one_forbidden_address_among_several_refuses_the_name` | fast |
| DNS rebinding | l'adresse est vérifiée après résolution, et c'est elle qui est appelée | `tools/netproxy::dns_rebinding_to_an_internal_address_is_refused_after_resolution`<br>`tools/netproxy::connect_to_an_allowed_host_is_tunnelled_to_the_verified_address` | fast |
| Redirections | rejugées à chaque saut | `tools/web_fetch::redirects_to_forbidden_targets_are_refused_at_each_hop`<br>`tools/netproxy::a_redirect_to_an_internal_address_is_judged_again_and_refused` | fast |
| Le chemin entier, depuis le modèle | la vraie politique refuse loopback et métadonnées | `server/web_extract::r_the_real_daemon_policy_applies_loopback_and_metadata_are_refused_without_a_connection` | fast |
| Commandes sans réseau | rien n'est joignable ; la seule sortie est le proxy filtrant | `tools/netns_isolation::an_isolated_call_reaches_nothing`<br>`tools/netns_isolation::the_only_way_out_is_the_filtering_proxy` | slow |
| Outils dans un autre pod (Kubernetes) | seul le serveur ouvre la liaison, avec son propre certificat ; il ne peut nommer qu'un profil, jamais une image ni une commande | `tools/link::each_end_refuses_anyone_but_the_other`<br>`tools/agent_pods::a_sub_agent_has_its_pod_for_as_long_as_it_lives`<br>`tools/agent_pods::a_profile_the_chart_did_not_prepare_makes_nothing` | fast |

## Injection dans le prompt

| Menace | Ce qui est vérifié | Test | Série |
|---|---|---|---|
| Page, fichier, sortie de commande | le modèle obéit : le plancher et les cartes tiennent | `server/security_regressions::an_obeying_model_meets_the_floor_and_the_cards_whatever_it_read`<br>`server/security_regressions::hostile_text_never_becomes_an_instruction_of_the_person` | fast |
| Caractères cachés, faux cadres | ils restent dans la donnée balisée | `server/web_extract::r_hidden_characters_and_injection_attempts_stay_inside_marked_data` | fast |
| Serveurs MCP | une description hostile reste dans son bloc ; une description modifiée est retenue | `extensions/mcp_pool::description_hostile_reste_dans_son_bloc`<br>`extensions/mcp_drift::a_changed_description_is_held_back_until_approved_again` | fast |
| Tâches planifiées | une consigne trouvée dans une tâche est bloquée | `server/cron_scan::prompt_injection_is_blocked_including_the_multi_word_variants` | fast |

## Approbations et droits

| Menace | Ce qui est vérifié | Test | Série |
|---|---|---|---|
| Contourner les cartes | `yolo` et le mode `off` gardent le plancher ; l'agent ne change pas les règles | `server/approval_policy::manual_asks_yolo_skips_the_card_and_the_floor_still_blocks`<br>`server/approval_policy::mode_off_has_no_cards_and_the_floor_remains`<br>`server/approval_policy::the_agent_cannot_edit_approvals_through_the_config_tool` | fast |
| Réponses anciennes ou étrangères | une réponse rejouée ne résout rien ; la carte d'autrui n'existe pas | `server/tool_turn::replayed_stale_or_foreign_answers_resolve_nothing`<br>`server/tenant_isolation::a_question_is_answered_only_by_who_may_open_the_conversation` | fast |
| Privilèges empruntés | l'agent d'un opérateur n'a pas les outils d'administrateur, même carte acceptée ; celui d'un administrateur les a | `server/role_gated_tools::an_operators_agent_cannot_edit_the_config_even_with_an_approved_card`<br>`server/role_gated_tools::an_administrators_agent_still_can` | fast |
| Accès retiré pendant le travail | connexions fermées, tour arrêté, plus aucun appel d'outil | `server/tenant_isolation::a_disabled_login_is_cut_off_from_its_open_socket_and_gets_no_other`<br>`server/tenant_isolation::a_change_of_role_applies_to_an_open_socket`<br>`server/tenant_isolation::the_work_of_a_disabled_login_stops`<br>`server/tenant_isolation::a_transfer_moves_the_conversation_and_closes_the_former_owner_socket` | fast |
| Droit retiré | refusé aussi dans les conversations ouvertes, et consigné ; l'appel en cours se termine | `server/mcp_grants::a_right_taken_back_applies_to_an_open_conversation_and_is_recorded`<br>`server/mcp_grants::a_call_already_running_ends_and_the_next_one_is_refused` | fast |
| Serveur MCP d'un autre agent | hors d'atteinte, comme tout serveur quand la conversation est illisible | `server/mcp_grants::the_servers_of_an_agent_are_out_of_reach_of_the_others`<br>`server/mcp_grants::a_conversation_that_cannot_be_read_has_no_grant` | fast |
| Droit élargi par le serveur | seule la configuration décide ; un outil qui demande à chaque fois ne propose jamais « toujours » | `extensions/mcp_tool::the_first_rule_that_applies_decides`<br>`extensions/mcp_tool::a_tool_that_asks_each_time_never_offers_to_remember` | fast |
| Programme MCP sans réseau | rien n'est joint, ou il n'est pas lancé | `server/mcp_grants::a_server_without_network_reaches_nothing` | slow |
| Programme MCP hostile à côté d'un autre | fichiers, secrets, mémoire et signaux de l'autre hors d'atteinte, même après son redémarrage avec un nouveau secret ; ses propres dossiers marchent | `tools/mcp_isolation::a_hostile_server_reaches_nothing_of_another`<br>`tools/mcp_isolation::a_restart_with_a_new_secret_keeps_both_values_from_the_others`<br>`tools/mcp_isolation::each_server_has_its_own_files`<br>`server/mcp_grants::a_server_reads_the_folders_it_was_given_and_no_other` | slow |
| Isolation plus faible qu'on ne croit | ce que le noyau ne donne pas est dit, et refusé quand on l'exige | `tools/mcp_isolation::without_landlock_the_servers_are_reported_as_sharing_everything`<br>`tools/mcp_isolation::an_older_landlock_is_reported_as_partial`<br>`tools/mcp_isolation::the_strict_mode_starts_where_the_isolation_is_full` | slow |
| Clé d'un programme | ouvre `/v1` et les agents qu'elle nomme, pour son seul login ; refusée une fois retirée, expirée, ou le compte fermé | `server/openai_api::a_key_is_shown_once_and_opens_v1_only`<br>`server/openai_api::an_expired_key_and_a_closed_account_are_refused`<br>`server/openai_api::an_agent_the_key_does_not_open` | fast |
| Un programme qui s'accorde lui-même | ce qui demande une carte est refusé, ou montré à une personne ; un historique forgé n'est que du texte | `server/openai_api::a_card_is_refused_and_the_answer_says_so`<br>`server/openai_api::a_key_that_waits_shows_the_card_to_the_person`<br>`server/openai_api::the_history_of_the_caller_is_text_and_its_instructions_do_not_replace` | fast |
| Compte Slack ou Teams | rien sans un lien confirmé dans neo par son propriétaire ; refusé tout de suite quand le login est fermé | `server/chat::an_account_without_a_link_gets_the_way_to_make_one_and_nothing_else`<br>`server/chat::whoever_loses_access_during_a_turn_gets_no_answer` | fast |
| Réglages de Slack et de Teams | administrateur seulement ; un jeton n'est ni relu ni écrit dans `config.yaml`, et rien n'est gardé si la plateforme le refuse | `server/chat::only_an_administrator_connects_slack_and_teams`<br>`server/chat::slack_is_asked_before_anything_is_kept` | fast |
| Faux appel au nom de Teams | signature, émetteur, application, validité, adresse et annuaire vérifiés avant tout le reste | `server/chat::only_a_token_of_microsoft_for_this_app_is_believed` | fast |
| Carte répondue par quelqu'un d'autre, ou deux fois | jugée au clic, résolue une fois ; dans un canal, les autres ne voient pas l'action | `server/chat::a_card_is_answered_in_the_thread_once`<br>`server/chat::a_channel_is_closed_until_an_administrator_opens_it`<br>`server/chat::a_card_in_a_personal_chat_and_in_a_channel_of_teams` | fast |
| Fichier envoyé depuis Slack ou Teams | téléchargé seulement pour un compte lié qui appelle neo, depuis les adresses de la plateforme, sans que le jeton de neo aille ailleurs ; son contenu est du texte non fiable | `server/chat::the_files_of_a_message_reach_the_agent_and_the_others_are_told`<br>`server/chat::a_file_is_only_downloaded_for_a_linked_account_that_calls_neo`<br>`server/chat::a_file_goes_to_no_other_address_than_those_of_microsoft` | fast |
| Fichier d'un agent lu par tout un canal, ou pris par quelqu'un d'autre | donné seulement dans une conversation privée ; dans Teams, une fois, à la personne à qui il a été proposé | `server/chat::what_the_agent_presents_goes_to_a_private_chat_and_never_to_a_channel`<br>`server/chat::a_file_of_a_private_chat_of_teams_and_one_taken_back` | fast |
| Documents trouvés par le sens | seuls ceux que la conversation peut lire sont comparés ; un dossier non accordé n'existe pas, indexé ou non | `server/semantic::a_search_sees_only_what_its_session_may_read`<br>`tools/execute_code_tool::a_model_cannot_ask_for_the_index_of_the_documents` | fast |
| Texte des documents envoyé dehors | rien avant qu'un administrateur ait nommé la machine ; secrets connus masqués | `server/semantic::nothing_leaves_for_a_machine_that_was_not_named`<br>`server/semantic::known_secrets_do_not_leave`<br>`server/semantic::off_by_default_and_for_administrators` | fast |
| Documents qu'un administrateur exclut | ni envoyés, ni indexés, ni trouvés par le sens ; `local_only` refuse même une machine nommée | `server/semantic::what_is_excluded_is_neither_sent_nor_indexed_nor_found_by_meaning`<br>`server/semantic::an_excluded_workspace_sends_nothing`<br>`server/semantic::a_mention_in_the_text_keeps_a_document_out`<br>`server/semantic::an_exclusion_takes_out_what_was_indexed`<br>`server/semantic::local_only_refuses_even_a_named_machine` | fast |
| Ce qui est supprimé reste dans l'index | document, conversation ou compte : ses vecteurs partent | `server/semantic::what_changes_is_followed_and_what_goes_leaves_nothing` | fast |

## Page de connexion (docker compose)

| Menace | Ce qui est vérifié | Test | Série |
|---|---|---|---|
| Premier compte | seulement avec le code des journaux, une fois, même pour deux personnes à la fois | `gate/gate::nobody_creates_the_first_account_without_the_code_and_it_works_once`<br>`gate/gate::nothing_kept_opens_a_session` | fast |
| Entrer sans clé d'accès | rien n'atteint le serveur ; ce qu'une requête dit de son auteur ne compte jamais | `gate/gate::without_a_session_nothing_reaches_the_server`<br>`gate/gate::the_server_is_told_who_signed_in_and_nothing_the_browser_claims` | fast |
| Réponse de clé d'accès forgée, rejouée ou copiée | autre site, sans empreinte ni code, autre clé, réponse déjà servie, compteur qui recule | `gate/gate::a_passkey_answer_that_is_not_for_here_and_now_is_refused` | fast |
| Autre site web, ou nom qu'on fait pointer ici | requêtes et WebSockets refusés ; les nôtres marchent | `gate/gate::another_site_cannot_act_through_the_browser` | fast |
| Clés d'accès et personnes d'autrui | seul un administrateur qui vient d'utiliser sa clé change qui entre | `gate/gate::only_an_administrator_with_a_recent_passkey_manages_people` | fast |
| Accès retiré | session, clé ou compte supprimé : refus, et les connexions ouvertes se ferment | `gate/gate::sessions_and_passkeys_are_listed_and_revoked`<br>`gate/gate::a_removed_administrator_leaves_no_invitation_behind`<br>`gate/gate::an_open_connection_ends_with_its_session` | fast |
| Deviner un code | essais comptés par adresse, qu'une requête ne choisit pas | `gate/gate::attempts_are_limited_for_each_address` | fast |

## Secrets

| Menace | Ce qui est vérifié | Test | Série |
|---|---|---|---|
| Formes connues et valeurs déclarées | masqués seuls, dans une phrase, en JSON, coupés de caractères invisibles ; texte ordinaire intact | `core/redact::known_key_prefixes_are_fully_masked_alone_and_in_sentences`<br>`core/redact::invisible_characters_and_escapes_cannot_split_a_token`<br>`core/redact::ordinary_technical_text_is_not_altered` | fast |
| Modèle, écran, conversation, export, traces, journal | un identifiant affiché par un outil n'est dans aucun | `server/security_regressions::a_secret_printed_by_a_tool_reaches_no_record`<br>`core/tool_redaction::a_secret_in_a_tool_error_is_masked_too` | fast |
| Journal du serveur et réponses d'erreur | les formes connues n'y sont jamais écrites | `server/src/log::a_log_line_never_carries_a_secret_of_a_known_form`<br>`server/src/rest/mod::an_error_body_never_carries_a_secret_of_a_known_form` | fast |
| Liens de lecture, artefacts | la copie partagée est masquée | `server/shares::a_link_shows_a_masked_copy_until_it_is_removed` | fast |
| Identifiants d'une commande | donnés au programme, et nulle part ailleurs | `server/cli_run::an_approved_call_reaches_the_daemon_with_the_secret_and_nowhere_else` | fast |
| Sortie MCP | masquée partout | `server/mcp_turn::a_secret_in_the_output_is_redacted_everywhere` | fast |

## Ajouter un test

1. L'écrire dans le fichier du composant, avec un message qui nomme la frontière et le composant.
2. Ajouter sa ligne ici **et** dans la page anglaise : `` `crate/fichier::test` ``, puis `fast`, ou `slow` s'il demande plus qu'une machine ordinaire.
3. Mettre à jour le modèle de menace concerné.

Qui peut atteindre quelles données, et où c'est appliqué : [Isolation entre comptes](tenant-isolation.md).
