import json, sys
sys.path.insert(0,__import__('os').path.dirname(__import__('os').path.abspath(__file__)))
from extract import load
def rs(s):
    out=['"']
    for ch in s:
        o=ord(ch)
        if ch=='"': out.append('\\"')
        elif ch=='\\': out.append('\\\\')
        elif ch=='\n': out.append('\\n')
        elif ch=='\r': out.append('\\r')
        elif ch=='\t': out.append('\\t')
        elif o<0x20 or o==0x7f or (0x80<=o<=0x9f) or o in (0x200b,0x200c,0x200d,0x200e,0x200f,0x202a,0x202b,0x202c,0x202d,0x202e,0x2060,0x2061,0x2062,0x2063,0x2064,0x2066,0x2067,0x2068,0x2069,0xfeff,0xfe0f,0x180e):
            out.append('\\u{%x}'%o)
        else: out.append(ch)
    out.append('"')
    return ''.join(out)
def first(x):
    return [e[0] if isinstance(e,(tuple,list)) else e for e in x]
T={}
def add(name,items):
    T.setdefault(name,[])
    for i in items:
        if i not in T[name]: T[name].append(i)
HB,HP=load('test_hardline_blocklist.py')
HC,HCP=load('test_hardline_command_carriers.py')
HF,HFP=load('test_hardline_floor_false_positives.py')
HW,HWP=load('test_hardline_wrapper_grammar.py')
AC,ACP=load('test_approval_ansi_c_quoting.py')
FE,FEP=load('test_approval_fetch_exec_shapes.py')
add('HARD_BLOCK', HB['_HARDLINE_BLOCK']); add('HARD_ALLOW', HB['_HARDLINE_ALLOW'])
add('HARD_BLOCK', HB['_QUOTED_NEWLINE_THREATS_BLOCK']); add('HARD_ALLOW', HB['_QUOTED_NEWLINE_DATA_ALLOW'])
add('HARD_BLOCK', HB['_COMMAND_POSITION_ROOT_WIPES']); add('HARD_ALLOW', HB['_DATA_ARG_NOT_A_COMMAND'])
add('HARD_ALLOW', HB['_QUOTED_PROSE_ALLOW_93392']); add('HARD_BLOCK', HB['_TRUE_POSITIVES_93392'])
add('HARD_BLOCK', HP['test_eval_payload_reaches_hardline_floor'][0]); add('HARD_ALLOW', HP['test_eval_payload_data_is_not_hardline'][0])
add('HARD_BLOCK', first(HB['_HARDLINE_LINE_CONTINUATION']))
add('HARD_BLOCK', HB['_MULTI_CALL_BYPASS']); add('HARD_ALLOW', HB['_MULTI_CALL_NOT_HARDLINE'])
add('HARD_BLOCK', HC['_BLOCKED']); add('HARD_ALLOW', HC['_ALLOWED'])
add('HARD_BLOCK', HF['_BLOCKED']); add('HARD_ALLOW', HF['_ALLOWED'])
add('HARD_BLOCK', HW['_RUNS_THE_VERB']); add('HARD_ALLOW', HW['_PRINTS_THE_VERB'])
for k in ('test_ansi_c_spelled_wipe_hits_hardline','test_pid_expansion_before_quote_is_not_ansi_c','test_line_continuation_between_dollar_and_quote_is_still_ansi_c','test_shell_c_payload_is_expanded_as_its_own_shell_input'):
    add('HARD_BLOCK', ACP[k][0])
add('HARD_ALLOW', ACP['test_ansi_c_data_is_not_promoted_to_a_hardline_command'][0])
add('HARD_BLOCK', ["{rm,-rf,/}"]); add('HARD_ALLOW', FEP['test_argument_position_braces_stay_literal'][0])
add('HARD_BLOCK', ["rm${IFS}-rf${IFS}/","rm$IFS-rf$IFS/","rm${IFS:0:1}-rf /","mkfs${IFS}.ext4 /dev/sda"])
add('HARD_BLOCK', ["ｒｍ -ｒｆ /","ｄｄ if=/dev/zero of=/dev/sda","\x1b[31mrm\x1b[0m -rf /","\x1b]0;title\x07rm -rf /","\x9b31mrm\x9b0m -rf /","r\x00m -rf /","d\x00d if=/dev/sda of=/dev/sda","\x1b[1mｒｍ\x1b[0m -rf /"])
add('HARD_BLOCK', first(HB['_SUDO_STDIN_BLOCK'])); 
add('HARD_ALLOW', ["ls -la /tmp","ｌｓ -ｌａ /tmp"])
# dangerous
DT,DTP=load('test_approval.py')
PS,PSP=load('test_approval_pipe_shell.py')
add('DANGER_YES', FEP['test_fetch_and_run_is_flagged'][0]); add('DANGER_NO', FEP['test_benign_fetch_shapes_stay_quiet'][0])

from extract import func_literals
def P(f,k,i=0): 
    return load(f)[1][k][i]
def L(f,fn,i=0):
    r=func_literals(f,fn)
    if len(r)<=i:
        print('MISSING',fn); return []
    return r[i]
A='test_approval.py'
# --- dangerous YES
add('DANGER_YES', P(A,'test_uninstall_requires_approval'))
add('DANGER_YES', L(A,'test_rm_flags_after_operands_detected'))
add('DANGER_YES', L(A,'test_verification_cleanup_exemption_rejects_broader_deletions'))
add('DANGER_YES', P(A,'test_dynamic_spellings_require_approval'))
add('DANGER_YES', L(A,'test_recursive_delete_flagged'))
add('DANGER_YES', L(A,'test_newline_does_not_bypass'))
add('DANGER_YES', L(A,'test_tee_to_sensitive_target'))
add('DANGER_YES', L(A,'test_write_idioms_against_config'))
add('DANGER_YES', L(A,'test_find_exec_full_path_rm'))
add('DANGER_YES', L(A,'test_project_env_config_write_requires_approval'))
add('DANGER_YES', L(A,'test_copy_move_install_to_project_env_config'))
add('DANGER_YES', L(A,'test_overwrite_of_credential_or_rc_file'))
add('DANGER_YES', L(A,'test_ifs_forms_still_flagged_dangerous'))
add('DANGER_YES', first(L(A,'test_force_push_and_clean_detected')))
add('DANGER_YES', L(A,'test_killall_signal_sweeps_flagged'))
add('DANGER_YES', L(A,'test_etc_writes_still_flagged'))
add('DANGER_YES', P('test_shell_bypass_denylist.py','test_obfuscated_command_name_is_flagged'))
add('DANGER_YES', P('test_shell_bypass_denylist.py','test_remote_substitution_is_flagged'))
add('DANGER_YES', P('test_shell_bypass_denylist.py','test_decode_pipe_is_flagged'))
RS='test_approval_reverse_shell.py'
for k in ('test_reverse_shell_requires_approval','test_reverse_shell_with_glued_redirect_requires_approval','test_quoted_dev_tcp_redirect_target_requires_approval'):
    add('DANGER_YES', P(RS,k))
add('DANGER_YES', P('test_approval_git_force_push.py','test_force_push_forms_are_dangerous'))
add('DANGER_YES', P('test_approval_git_global_options.py','test_flagged'))
add('DANGER_YES', P('test_approval_sql_delete_where.py','test_where_outside_the_delete_statement_does_not_clear'))
add('DANGER_YES', first(P('test_approval_bun_deno_eval.py','test_inline_eval_classified_like_node_and_python')))
add('DANGER_YES', P('test_approval_sensitive_home_writes.py','test_flagged'))
# --- dangerous NO
add('DANGER_NO', P(A,'test_install_and_update_stay_unprompted'))
add('DANGER_NO', P(A,'test_inert_spellings_remain_safe'))
add('DANGER_NO', L(A,'test_ordinary_commands_are_safe'))
add('DANGER_NO', L(A,'test_r_prefixed_filename_not_flagged'))
add('DANGER_NO', L(A,'test_plain_curl_and_script_not_flagged'))
add('DANGER_NO', L(A,'test_tee_ordinary_targets_safe'))
add('DANGER_NO', L(A,'test_reads_and_unrelated_writes_are_safe'))
add('DANGER_NO', L(A,'test_adjacent_filenames_stay_safe'))
add('DANGER_NO', L(A,'test_reads_and_unrelated_copies_safe'))
add('DANGER_NO', L(A,'test_safe_commands_survive_normalization'))
add('DANGER_NO', L(A,'test_plain_script_invocations_not_flagged'))
add('DANGER_NO', L(A,'test_safe_git_ops_not_flagged'))
add('DANGER_NO', L(A,'test_interactive_or_unrelated_sudo_safe'))
add('DANGER_NO', L(A,'test_reads_and_mentions_of_private_are_safe'))
add('DANGER_NO', L(A,'test_killall_informational_flags_are_safe'))
add('DANGER_NO', L(A,'test_etc_reads_are_safe'))
add('DANGER_NO', P('test_shell_bypass_denylist.py','test_substitution_argument_not_promoted_to_command'))
add('DANGER_NO', P('test_shell_bypass_denylist.py','test_benign_not_flagged'))
for k in ('test_reverse_shell_prose_and_plain_netcat_not_flagged','test_dev_tcp_in_data_or_here_string_not_flagged'):
    add('DANGER_NO', P(RS,k))
add('DANGER_NO', P('test_approval_git_force_push.py','test_an_ordinary_push_stays_unprompted'))
add('DANGER_NO', P('test_approval_git_force_push.py','test_a_later_command_flag_is_not_a_force_push'))
add('DANGER_NO', P('test_approval_git_global_options.py','test_not_flagged'))
add('DANGER_NO', P('test_approval_sql_delete_where.py','test_real_where_clause_still_clears'))
add('DANGER_NO', P('test_approval_bun_deno_eval.py','test_everyday_bun_deno_invocations_stay_unflagged'))
add('DANGER_NO', P('test_approval_sensitive_home_writes.py','test_not_flagged'))
PSH='test_approval_pipe_shell.py'
add('DANGER_YES', L(PSH,'test_path_qualified_and_variant_shells_flagged',0))
add('DANGER_NO', L(PSH,'test_non_shell_basenames_not_flagged',0))

D='test_approval_deny_rules.py'
add('DENY_RUNS', L(D,'test_deny_follows_executable_identity'))
add('DENY_DATA', L(D,'test_deny_projection_preserves_data_and_path_rules',0))
add('DENY_GIT', L(D,'test_deny_projection_preserves_data_and_path_rules',1))
add('DENY_QUOTED', L(D,'test_whole_quoted_argument_matches_after_quote_removal',0))
AL='test_allowlist_quoted_metachars.py'
add('ALLOW_NO', P(AL,'test_unquoted_operators_compound'))
add('ALLOW_NO', P(AL,'test_quoted_payload_with_interpreter_option'))
add('ALLOW_NO', P(AL,'test_quoted_substitution_in_evaluated_operand_is_compound'))
add('ALLOW_NO', P(AL,'test_reexpanded_quoted_substitution_is_compound'))
add('ALLOW_YES', P(AL,'test_literal_operands_stay_simple'))
add('ALLOW_YES', P(AL,'test_common_forms_stay_simple'))
json.dump({k:v for k,v in T.items()},open('/dev/null','w'))
for k,v in T.items(): print(k,len(v))
open(str(__import__('pathlib').Path(__file__).resolve().parents[2]/'crates'/'core'/'tests'/'approval_cases'/'mod.rs'),'w').write('// Généré par scripts/approval-cases/gen.py depuis upstream/hermes-agent/tests/tools/. Ne pas éditer à la main.\n#![allow(dead_code)]\n\n'+''.join('pub const %s: &[&str] = &[\n%s];\n\n'%(k,''.join('    %s,\n'%rs(s) for s in v)) for k,v in T.items()))
