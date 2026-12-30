# Modèle de menace : client MCP (OAuth, SSE, ressources, prompts)

Complète `threat-model-skills-mcp-memory.md` (démon MCP) et `threat-model-memory-webhooks.md` (plugins). Un serveur MCP, un
serveur d'autorisation et le texte qu'ils renvoient sont des **sources non fiables**.

| Menace | Mesure | Test |
|---|---|---|
| Serveur gelé ou en boucle de plantage qui épuise les ressources ou garde des outils proposés | échecs comptés, relance à délai croissant borné, `degraded` puis `disabled` jusqu'à intervention, ping facultatif, plus d'outil figé pour un serveur dégradé | `mcp_health.rs` |
| Fuite dans l'état de santé | `last_error` d'une ligne, expurgé des secrets, 160 octets, sans URL ni contenu d'appel ; journal : noms et états | `le_dernier_message_est_court_...`, `rows_carry_health_...` |
| SSRF par les métadonnées OAuth (serveur d'autorisation, jeton, enregistrement, révocation vers `169.254.169.254`, réseau interne) | https seul ; hôte = serveur MCP ou `mcp.oauth.allowed_hosts` (humain) ; envoi par le client SSRF de `web_fetch` (public seulement, résolution épinglée, aucune redirection, 64 Kio, 15 s) | `hostile_or_inconsistent_metadata_is_refused`, `a_plain_http_endpoint_is_refused_...` |
| Détournement de l'adresse de retour (en-tête `Host` forgé) | `redirect_base` réglage humain, https, plancher `config` ; jamais dérivée d'une requête | `the_redirect_base_is_required_...`, `config_mcp_health.rs` |
| Rejeu / vol du `state`, CSRF sur le callback | `state` 256 bits, à usage unique, 10 min, comparaison en temps constant, premier retour terminal gagne, flux lié au `login` de l'app (état/annulation) | `the_state_is_single_use_...`, `one_flow_per_server_..._owner_binding` |
| Mix-up (autre émetteur) | `iss` vérifié quand présent (obligatoire si annoncé), `issuer` des métadonnées = URL du serveur d'autorisation, `resource` = serveur MCP | `the_issuer_of_the_callback_is_checked` |
| Enregistrement dynamique fabriqué | réponse refusée si elle ne garde pas notre `redirect_uri` ou sans `client_id` | `hostile_...` |
| Fuite du jeton (API, journal, erreur, modèle, démon d'outils) | jamais renvoyé ; `Debug` muet ; erreurs sans corps du serveur ; posé seulement dans l'en-tête HTTP (sensible) du serveur ; fichier 0600 | `errors_never_carry_a_token_...`, `mcp_auth.rs`, `the_file_store_...` |
| Jeton de rafraîchissement rejoué / course | un seul rafraîchissement à la fois, rotation, `invalid_grant` efface | `concurrent_refreshes_...` |
| Élicitation pour hameçonner (mot de passe, URL) | désactivée par défaut ; types simples ; `mode: url` refusé ; avertissement « secret » ; nom du serveur dans la carte ; jamais de réponse automatique ; sans humain : `decline` | `mcp_requests.rs` (serveur), `elicit.rs` (unités) |
| Sampling pour dépenser le modèle / exfiltrer le contexte | désactivé par défaut ; carte à chaque demande sans « toujours » ; messages montrés ; plafonds (jetons, par appel, par heure) ; texte seul, aucun outil ; aucun contexte de la session envoyé ; sans humain : refus ; modèle permis au profil | `a_sampling_request_needs_a_card_...`, `sampling.rs` |
| Réponse livrée au mauvais serveur ou à la mauvaise session | gestionnaire lié au client et à l'appel en cours ; plusieurs appels actifs : refus | `a_server_request_is_answered_by_the_handler_...` |
| « Rug pull » (description ou schéma changé après approbation) | empreinte par outil, outil changé/nouveau non figé tant qu'il n'est pas ré-approuvé ; base prise à la première utilisation, renouvelée au changement de configuration | `mcp_drift.rs` |
| Paquet malveillant lancé par `npx`/`uvx` | contrôle OSV : `MAL-*` bloque ; hôte fixe `api.osv.dev` ; panne = `deny` par défaut ; verdicts en cache 0600 | `mcp_osv.rs`, `mcp_health_oauth.rs` |
| Serveur de plugin qui s'octroie OAuth / élicitation / sampling | `plugin_server_def` : tout forcé à faux, approbation par appel forcée | `plugin_servers_keep_approval_...` |
| Droit retiré (serveur, outil, agent) mais encore utilisable dans une conversation ouverte | droits rejugés à CHAQUE appel, après la carte (`McpGate`) ; conversation ou liste illisible = refus ; refus au journal d'audit ; l'appel en cours se termine | `mcp_grants.rs` : `a_right_taken_back_...`, `a_call_already_running_...`, `a_conversation_that_cannot_be_read_has_no_grant` |
| Serveur d'un agent appelé par un autre | un serveur de profil n'est accordé qu'à ce profil, au gel de la conversation et à l'appel | `the_servers_of_an_agent_are_out_of_reach_of_the_others` |
| Outil dangereux couvert par un ancien « toujours » | `tools.ask` : carte à chaque appel, sous une autre clé, sans « toujours » | `a_tool_can_ask_each_time_...` |
| Serveur qui se dit inoffensif (`readOnlyHint`) | les annotations ne sont pas lues ; seule la configuration décide (`McpServerDef::grant`) | `mcp_tool.rs` : `the_first_rule_that_applies_decides` |
| Programme stdio qui exfiltre | `network: false` : espace de noms réseau vide, sinon refus de lancer (jamais de repli) | `a_server_without_network_reaches_nothing` |
| Programme stdio qui lit les secrets ou les fichiers d'un autre | un domaine Landlock par serveur, niveau mesuré et affiché ; `mcp.require_isolation` refuse moins que complet | `crates/tools/tests/mcp_isolation.rs` |
| Un agent règle ces options lui-même | `mcp.*` et `mcp_servers.*` au plancher de l'outil `config` | `floor_keys_are_refused_for_set_and_unset` (clés ajoutées) |

Risques restants : les serveurs stdio partagent un compte et ne sont séparés que par le noyau (Landlock ; niveau dit dans « Droits effectifs », [détail](threat-model-skills-mcp-memory.md#7-risques-résiduels-acceptés)) ;
jetons OAuth en clair sur disque (0600) jusqu'au branchement du coffre ; le
contrôle OSV ne voit que le premier paquet nommé et ne couvre pas les dépendances transitives ; le
plafond de jetons du sampling est une coupe de la réponse ; la ré-approbation d'un outil ne protège
pas contre un serveur qui change son COMPORTEMENT sans changer sa description.
