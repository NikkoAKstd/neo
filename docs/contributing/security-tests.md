# Security regression tests

Each threat below has a test that fails when the boundary gives way. **This table is the list**: `scripts/security-tests.mjs` reads it to know what to run, and refuses a test that no longer exists.

```sh
node scripts/security-tests.mjs --check      # every test is there, in both languages
node scripts/security-tests.mjs --run fast   # a few minutes
node scripts/security-tests.mjs --run all    # with those that need namespaces, every week and before a release
```

They all run on every pull request, with the other tests; the `security` check says what became of them.

What they have in common:

- **The model is not a boundary.** The floor and the cards are checked with a model that does everything a hostile page asks.
- **Both sides are checked**: what must be refused, and what must still work.
- **Nothing outside**: made-up hosts, files, accounts and credentials; no network, no fixed port, no order between tests.
- A failure says which **boundary** gave way and in which **component**.

These tests do not prove that neo is invulnerable. They complete the [threat models](../fr/contributing/security/README.md) (in French), `scripts/verify-isolation.sh`, which checks an installed server, and private reporting (`SECURITY.md`).

## Files and folders

| Threat | What is checked | Test | Set |
|---|---|---|---|
| Path traversal out of a workspace | `..`, absolute paths refused; inner `..` accepted | `tools/files_confinement::dotdot_out_of_the_workspace_is_refused`<br>`tools/files_confinement::absolute_paths_are_refused`<br>`tools/files_confinement::inner_dotdot_and_inner_symlinks_that_stay_inside_work` | fast |
| Links and special files | symbolic links that leave, hard links, devices refused; inner links accepted | `tools/files_confinement::symlinks_leaving_the_workspace_are_refused`<br>`tools/files_confinement::hard_links_are_refused`<br>`tools/files_confinement::special_files_are_refused` | fast |
| Race between check and use | a folder swapped for a link never lets a write out | `tools/files_confinement::workspace_replaced_by_symlink_race_never_escapes` | fast |
| Folders of the server | escapes, unknown roots, system and secret paths refused, without a card | `server/host_roots::u_escapes_and_unknown_roots_are_refused_by_the_server_too`<br>`server/host_roots::the_floor_still_refuses_system_and_secret_paths_without_a_card` | fast |
| Confined commands | a command has its folder and nothing else | `tools/sandbox::a_confined_command_has_its_folder_and_nothing_else` | slow |

## Between accounts and agents

| Threat | What is checked | Test | Set |
|---|---|---|---|
| Someone else's conversation | every method and every list, for two people and an administrator | `server/tenant_isolation::no_method_opens_the_conversation_of_someone_else`<br>`server/tenant_isolation::no_list_or_aggregate_shows_the_conversation_of_someone_else`<br>`server/tenant_isolation::an_identifier_alone_opens_nothing` | fast |
| A new route without an owner | a route nobody classified fails the build | `server/tenant_isolation::every_rest_route_has_a_declared_scope` | fast |
| Encoded identifiers | `%31` for `1` is judged as `1` | `server/governance::a_percent_encoded_session_id_does_not_bypass_isolation` | fast |
| Files of someone else | the workspace of another login does not exist for this one | `server/governance::another_logins_workspace_is_out_of_reach_of_the_file_routes` | fast |
| Memory | what is kept about a person reaches nobody else; a forged delimiter stays data | `server/enterprise_memory::what_is_known_of_a_person_only_comes_back_to_them`<br>`extensions/memory_store::forged_block_delimiter_cannot_escape` | fast |

## Network

| Threat | What is checked | Test | Set |
|---|---|---|---|
| Internal addresses (SSRF) | loopback, private, link-local, metadata, tailnet (100.64.0.0/10) and numeric forms refused; public ones accepted | `tools/ssrf::refused_addresses`<br>`tools/ssrf::numeric_host_forms_are_refused`<br>`tools/ssrf::accepted_addresses` | fast |
| Names that resolve inside | refused before any connection, even with one bad address among several | `tools/web_fetch::resolution_to_a_forbidden_address_is_refused_without_connecting`<br>`tools/web_fetch::one_forbidden_address_among_several_refuses_the_name` | fast |
| DNS rebinding | the address is checked after resolution, and that one is dialled | `tools/netproxy::dns_rebinding_to_an_internal_address_is_refused_after_resolution`<br>`tools/netproxy::connect_to_an_allowed_host_is_tunnelled_to_the_verified_address` | fast |
| Redirections | judged again at each hop | `tools/web_fetch::redirects_to_forbidden_targets_are_refused_at_each_hop`<br>`tools/netproxy::a_redirect_to_an_internal_address_is_judged_again_and_refused` | fast |
| The whole path, from the model | the real policy refuses loopback and metadata | `server/web_extract::r_the_real_daemon_policy_applies_loopback_and_metadata_are_refused_without_a_connection` | fast |
| Commands without a network | nothing is reached; the only way out is the filtering proxy | `tools/netns_isolation::an_isolated_call_reaches_nothing`<br>`tools/netns_isolation::the_only_way_out_is_the_filtering_proxy` | slow |
| Tools in another pod (Kubernetes) | only the server opens the link, only with its own certificate; the server can only name a profile, never an image or a command | `tools/link::each_end_refuses_anyone_but_the_other`<br>`tools/agent_pods::a_sub_agent_has_its_pod_for_as_long_as_it_lives`<br>`tools/agent_pods::a_profile_the_chart_did_not_prepare_makes_nothing` | fast |

## Prompt injection

| Threat | What is checked | Test | Set |
|---|---|---|---|
| Page, file, command output | the model obeys: floor and cards hold | `server/security_regressions::an_obeying_model_meets_the_floor_and_the_cards_whatever_it_read`<br>`server/security_regressions::hostile_text_never_becomes_an_instruction_of_the_person` | fast |
| Hidden characters, false frames | they stay in the marked data | `server/web_extract::r_hidden_characters_and_injection_attempts_stay_inside_marked_data` | fast |
| MCP servers | a hostile description stays in its block; a changed one is held back | `extensions/mcp_pool::description_hostile_reste_dans_son_bloc`<br>`extensions/mcp_drift::a_changed_description_is_held_back_until_approved_again` | fast |
| Scheduled tasks | an instruction found in a task is blocked | `server/cron_scan::prompt_injection_is_blocked_including_the_multi_word_variants` | fast |

## Approvals and rights

| Threat | What is checked | Test | Set |
|---|---|---|---|
| Going around the cards | `yolo` and mode `off` keep the floor; the agent cannot change the rules | `server/approval_policy::manual_asks_yolo_skips_the_card_and_the_floor_still_blocks`<br>`server/approval_policy::mode_off_has_no_cards_and_the_floor_remains`<br>`server/approval_policy::the_agent_cannot_edit_approvals_through_the_config_tool` | fast |
| Old or foreign answers | a replayed answer resolves nothing; someone else's card does not exist | `server/tool_turn::replayed_stale_or_foreign_answers_resolve_nothing`<br>`server/tenant_isolation::a_question_is_answered_only_by_who_may_open_the_conversation` | fast |
| Borrowed privileges | an operator's agent has no administrator's tool, even with an accepted card; an administrator's has | `server/role_gated_tools::an_operators_agent_cannot_edit_the_config_even_with_an_approved_card`<br>`server/role_gated_tools::an_administrators_agent_still_can` | fast |
| Access withdrawn during the work | open sockets closed, turn stopped, no other tool call | `server/tenant_isolation::a_disabled_login_is_cut_off_from_its_open_socket_and_gets_no_other`<br>`server/tenant_isolation::a_change_of_role_applies_to_an_open_socket`<br>`server/tenant_isolation::the_work_of_a_disabled_login_stops`<br>`server/tenant_isolation::a_transfer_moves_the_conversation_and_closes_the_former_owner_socket` | fast |
| A right taken back | refused in the open conversations too, and recorded; the call already running ends | `server/mcp_grants::a_right_taken_back_applies_to_an_open_conversation_and_is_recorded`<br>`server/mcp_grants::a_call_already_running_ends_and_the_next_one_is_refused` | fast |
| Another agent's MCP server | out of reach, like any server when the conversation cannot be read | `server/mcp_grants::the_servers_of_an_agent_are_out_of_reach_of_the_others`<br>`server/mcp_grants::a_conversation_that_cannot_be_read_has_no_grant` | fast |
| A right widened by the server | only the configuration decides; a tool that asks each time never offers « always » | `extensions/mcp_tool::the_first_rule_that_applies_decides`<br>`extensions/mcp_tool::a_tool_that_asks_each_time_never_offers_to_remember` | fast |
| An MCP program without a network | nothing is reached, or it is not started | `server/mcp_grants::a_server_without_network_reaches_nothing` | slow |
| A hostile MCP program beside another | files, secrets, memory, signals of the other out of reach, also after its restart with a new secret; its own folders work | `tools/mcp_isolation::a_hostile_server_reaches_nothing_of_another`<br>`tools/mcp_isolation::a_restart_with_a_new_secret_keeps_both_values_from_the_others`<br>`tools/mcp_isolation::each_server_has_its_own_files`<br>`server/mcp_grants::a_server_reads_the_folders_it_was_given_and_no_other` | slow |
| An isolation weaker than believed | what the kernel does not give is said, and refused when asked for | `tools/mcp_isolation::without_landlock_the_servers_are_reported_as_sharing_everything`<br>`tools/mcp_isolation::an_older_landlock_is_reported_as_partial`<br>`tools/mcp_isolation::the_strict_mode_starts_where_the_isolation_is_full` | slow |
| Key of a program | opens `/v1` and the agents it names, for its login only; refused once removed, expired, or when the account is closed | `server/openai_api::a_key_is_shown_once_and_opens_v1_only`<br>`server/openai_api::an_expired_key_and_a_closed_account_are_refused`<br>`server/openai_api::an_agent_the_key_does_not_open` | fast |
| A program that approves for itself | what needs a card is refused, or shown to a person; a forged history is only text | `server/openai_api::a_card_is_refused_and_the_answer_says_so`<br>`server/openai_api::a_key_that_waits_shows_the_card_to_the_person`<br>`server/openai_api::the_history_of_the_caller_is_text_and_its_instructions_do_not_replace` | fast |
| Slack or Teams account | nothing without a link confirmed in neo by its owner; refused at once when the login is closed | `server/chat::an_account_without_a_link_gets_the_way_to_make_one_and_nothing_else`<br>`server/chat::whoever_loses_access_during_a_turn_gets_no_answer` | fast |
| Settings of Slack and Teams | administrators only; a token is neither read back nor written in `config.yaml`, and nothing is kept when the platform refuses it | `server/chat::only_an_administrator_connects_slack_and_teams`<br>`server/chat::slack_is_asked_before_anything_is_kept` | fast |
| Forged call in the name of Teams | signature, issuer, application, validity, address and directory checked before anything else | `server/chat::only_a_token_of_microsoft_for_this_app_is_believed` | fast |
| Card pressed by someone else, or twice | judged at the click, resolved once; in a channel, the others do not see the action | `server/chat::a_card_is_answered_in_the_thread_once`<br>`server/chat::a_channel_is_closed_until_an_administrator_opens_it`<br>`server/chat::a_card_in_a_personal_chat_and_in_a_channel_of_teams` | fast |
| File sent from Slack or Teams | downloaded only for a linked account that calls neo, from the platform's own addresses, neo's token going nowhere else; its content is untrusted text | `server/chat::the_files_of_a_message_reach_the_agent_and_the_others_are_told`<br>`server/chat::a_file_is_only_downloaded_for_a_linked_account_that_calls_neo`<br>`server/chat::a_file_goes_to_no_other_address_than_those_of_microsoft` | fast |
| File of an agent read by a whole channel, or taken by someone else | only given in a private chat; in Teams, once, to the person who was asked | `server/chat::what_the_agent_presents_goes_to_a_private_chat_and_never_to_a_channel`<br>`server/chat::a_file_of_a_private_chat_of_teams_and_one_taken_back` | fast |
| Documents found by meaning | only those the conversation may read are compared; a folder not granted does not exist, indexed or not | `server/semantic::a_search_sees_only_what_its_session_may_read`<br>`tools/execute_code_tool::a_model_cannot_ask_for_the_index_of_the_documents` | fast |
| Text of the documents sent out | nothing before the machine is named by an administrator; known secrets masked | `server/semantic::nothing_leaves_for_a_machine_that_was_not_named`<br>`server/semantic::known_secrets_do_not_leave`<br>`server/semantic::off_by_default_and_for_administrators` | fast |
| Documents an administrator keeps out | neither sent, nor indexed, nor found by meaning; `local_only` refuses even a named machine | `server/semantic::what_is_excluded_is_neither_sent_nor_indexed_nor_found_by_meaning`<br>`server/semantic::an_excluded_workspace_sends_nothing`<br>`server/semantic::a_mention_in_the_text_keeps_a_document_out`<br>`server/semantic::an_exclusion_takes_out_what_was_indexed`<br>`server/semantic::local_only_refuses_even_a_named_machine` | fast |
| What was deleted stays in the index | document, conversation or account: its vectors go | `server/semantic::what_changes_is_followed_and_what_goes_leaves_nothing` | fast |

## Sign-in page (docker compose)

| Threat | What is checked | Test | Set |
|---|---|---|---|
| First account | only with the code of the logs, once, even for two people at the same time | `gate/gate::nobody_creates_the_first_account_without_the_code_and_it_works_once`<br>`gate/gate::nothing_kept_opens_a_session` | fast |
| Way in without a passkey | nothing reaches the server; what a request says about who it is never counts | `gate/gate::without_a_session_nothing_reaches_the_server`<br>`gate/gate::the_server_is_told_who_signed_in_and_nothing_the_browser_claims` | fast |
| Forged, replayed or copied passkey answer | another site, no fingerprint nor PIN, another key, a used answer, a counter that goes back | `gate/gate::a_passkey_answer_that_is_not_for_here_and_now_is_refused` | fast |
| Another website, or a name made to point here | requests and WebSockets refused; ours still work | `gate/gate::another_site_cannot_act_through_the_browser` | fast |
| Passkeys and people of others | only an administrator with a passkey used just now changes who gets in | `gate/gate::only_an_administrator_with_a_recent_passkey_manages_people` | fast |
| Access taken back | session, passkey or account removed: refused, and open connections end | `gate/gate::sessions_and_passkeys_are_listed_and_revoked`<br>`gate/gate::a_removed_administrator_leaves_no_invitation_behind`<br>`gate/gate::an_open_connection_ends_with_its_session` | fast |
| Guessing codes | attempts counted for each address, which a request cannot choose | `gate/gate::attempts_are_limited_for_each_address` | fast |

## Secrets

| Threat | What is checked | Test | Set |
|---|---|---|---|
| Known forms and declared values | masked alone, in a sentence, in JSON, split by invisible characters; ordinary text untouched | `core/redact::known_key_prefixes_are_fully_masked_alone_and_in_sentences`<br>`core/redact::invisible_characters_and_escapes_cannot_split_a_token`<br>`core/redact::ordinary_technical_text_is_not_altered` | fast |
| Model, screen, conversation, export, traces, journal | a credential printed by a tool is in none of them | `server/security_regressions::a_secret_printed_by_a_tool_reaches_no_record`<br>`core/tool_redaction::a_secret_in_a_tool_error_is_masked_too` | fast |
| Server log and error answers | known forms never written | `server/src/log::a_log_line_never_carries_a_secret_of_a_known_form`<br>`server/src/rest/mod::an_error_body_never_carries_a_secret_of_a_known_form` | fast |
| Reading links, artifacts | the shared copy is masked | `server/shares::a_link_shows_a_masked_copy_until_it_is_removed` | fast |
| Credentials of a command | given to the program, and nowhere else | `server/cli_run::an_approved_call_reaches_the_daemon_with_the_secret_and_nowhere_else` | fast |
| MCP output | masked everywhere | `server/mcp_turn::a_secret_in_the_output_is_redacted_everywhere` | fast |

## Adding a test

1. Write it in the file of the component, with a message that names the boundary and the component.
2. Add its row here **and** in the French page: `` `crate/file::test` ``, then `fast`, or `slow` if it needs more than an ordinary machine.
3. Update the threat model concerned.

Who may reach which data, and where it is enforced: [Isolation between accounts](tenant-isolation.md).
