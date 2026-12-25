//! Nommage des outils MCP (règle d'upstream `tools/mcp_tool_schema.py`) et expurgation.

use neo_extensions::mcp::{mcp_tool_name, redact, MCP_TOOL_NAME_MAX};

#[test]
fn nom_assaini() {
    assert_eq!(
        mcp_tool_name("github", "create-issue"),
        "mcp__github__create_issue"
    );
    assert_eq!(mcp_tool_name("my-srv", "a.b c/é"), "mcp__my_srv__a_b_c__");
}

#[test]
fn nom_trop_long_coupe_a_64_stable() {
    // 90 caractères : `mcp__` + 40 + `__` + 43 ; attendu calculé avec la règle d'upstream.
    let server = "a".repeat(40);
    let tool = "b".repeat(43);
    let n = mcp_tool_name(&server, &tool);
    assert_eq!(
        n,
        "mcp__aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa__bbbbbbbb_d8590cd4"
    );
    assert_eq!(n.len(), MCP_TOOL_NAME_MAX);
    assert_eq!(mcp_tool_name(&server, &tool), n);
    // Exactement 64 : inchangé.
    let tool62 = "c".repeat(64 - "mcp__s__".len());
    assert_eq!(mcp_tool_name("s", &tool62), format!("mcp__s__{tool62}"));
}

#[test]
fn redact_remplace_les_valeurs() {
    let secrets = vec![
        "tok-SECRET-123".to_string(),
        "abc".to_string(),
        "tok-SECRET".to_string(),
    ];
    let out = redact(
        "Bearer tok-SECRET-123 refused; abc stays; tok-SECRET too",
        &secrets,
    );
    assert_eq!(out, "Bearer *** refused; abc stays; *** too");
    assert_eq!(redact("rien", &[]), "rien");
}
