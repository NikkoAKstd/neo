//! `complete.path` et `complete.slash` : la complétion du composeur de hermex. Le démon d'outils est
//! factice (il répond ce que le test lui fait dire), les skills sont des fichiers d'un dossier de test.
#![cfg(unix)]

mod support;

use std::path::Path;

use serde_json::{json, Value};
use support::*;

fn skill(dir: &Path, name: &str, description: &str) {
    let d = dir.join("skills").join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\nbody\n"),
    )
    .unwrap();
}

fn script_list(srv: &Srv, content: &str) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("list_dir".into(), (true, content.into()));
}

/// `(text, meta)` of every item of a `complete.path` answer.
fn items(r: &Value) -> Vec<(String, String)> {
    r["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("no items in {r}"))
        .iter()
        .map(|i| {
            (
                i["text"].as_str().unwrap().to_owned(),
                i["meta"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.to_owned(), b.to_owned())
}

async fn path(c: &mut Client, id: i64, rt: &str, word: &str) -> Value {
    call(
        c,
        id,
        "complete.path",
        json!({"word": word, "session_id": rt, "profile": "default"}),
    )
    .await
}

#[tokio::test]
async fn a_folder_is_listed_dirs_first_and_filtered_by_the_typed_prefix() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    script_list(
        &srv,
        "src/docs/\nsrc/b.txt (2 bytes)\nsrc/a.txt (1 bytes)\nsrc/.hidden (1 bytes)",
    );

    let r = path(&mut c, 1, &rt, "src/").await;
    assert_eq!(
        items(&r),
        [
            pair("src/docs/", "dir"),
            pair("src/a.txt", "file"),
            pair("src/b.txt", "file")
        ],
        "{r}"
    );
    // The daemon was asked for the typed folder, one level, in this session's workspace.
    let (session, tool, args) = srv.daemon.execs().pop().unwrap();
    assert_eq!((session.as_str(), tool.as_str()), ("p_default", "list_dir"));
    assert_eq!(args["path"], "src");
    assert_eq!(args["depth"], 1);

    let r = path(&mut c, 2, &rt, "src/a").await;
    assert_eq!(items(&r), [pair("src/a.txt", "file")], "{r}");
    // A dot after the slash opts into hidden entries.
    let r = path(&mut c, 3, &rt, "src/.").await;
    assert_eq!(items(&r), [pair("src/.hidden", "file")], "{r}");
    // `.` lists the workspace root.
    let _ = path(&mut c, 4, &rt, ".").await;
    assert_eq!(srv.daemon.execs().pop().unwrap().2["path"], ".");
}

#[tokio::test]
async fn an_at_word_searches_names_across_the_workspace() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    script_list(
        &srv,
        "src/\nsrc/main.rs (3 bytes)\nsrc/mod.rs (3 bytes)\nsrc/maps/\n.git/\n.git/main (1 bytes)\n\
         node_modules/\nnode_modules/main.js (1 bytes)\nREADME.md (1 bytes)\nmain.md (1 bytes)",
    );
    let r = path(&mut c, 1, &rt, "@file:ma").await;
    // Names that start with it first (shorter path first), hidden and vendored folders left out.
    assert_eq!(
        items(&r),
        [
            pair("@file:main.md", "file"),
            pair("@file:src/main.rs", "file"),
        ],
        "{r}"
    );
    assert_eq!(srv.daemon.execs().pop().unwrap().2["depth"], 4);
    // `@name` offers folders too; `@file:` files only.
    let r = path(&mut c, 2, &rt, "@ma").await;
    let got = items(&r);
    assert!(got.contains(&pair("@folder:src/maps/", "dir")), "{r}");
    assert!(got.contains(&pair("@file:main.md", "file")), "{r}");
    // One character is not enough to search the whole tree: the root is listed (one level).
    let _ = path(&mut c, 3, &rt, "@m").await;
    let args = srv.daemon.execs().pop().unwrap().2;
    assert_eq!(
        (args["path"].as_str(), args["depth"].as_u64()),
        (Some("."), Some(1))
    );
}

#[tokio::test]
async fn paths_that_leave_the_workspace_or_have_no_session_complete_nothing() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    script_list(&srv, "secret (1 bytes)");
    for word in ["/etc/pass", "../x", "a/../../b", "@/../x"] {
        let r = path(&mut c, 1, &rt, word).await;
        assert!(items(&r).is_empty(), "{word}: {r}");
    }
    let r = call(
        &mut c,
        2,
        "complete.path",
        json!({"word": "src/", "profile": "default"}),
    )
    .await;
    assert!(items(&r).is_empty(), "no session: {r}");
    let r = path(&mut c, 3, &rt, "").await;
    assert!(items(&r).is_empty(), "{r}");
    assert!(srv.daemon.execs().is_empty(), "the daemon was never asked");
    let r = call(
        &mut c,
        4,
        "complete.path",
        json!({"word": "a", "session_id": "nope"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4001, "{r}");
}

#[tokio::test]
async fn slash_completes_skill_names_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    skill(dir.path(), "demo", "A demo skill");
    skill(dir.path(), "deploy", "Ship it");
    skill(dir.path(), "other", "Something else");
    let srv = start_in(dir, vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;

    let r = call(
        &mut c,
        1,
        "complete.slash",
        json!({"text": "/de", "session_id": rt}),
    )
    .await;
    let res = &r["result"];
    assert_eq!(res["replace_from"], 1, "{r}");
    let names: Vec<&str> = res["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["text"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["demo", "deploy"]);
    assert_eq!(res["items"][0]["display"], "/demo");
    assert_eq!(res["items"][0]["meta"], "A demo skill");
    assert_eq!(res["items"][0]["kind"], "skill");

    let all = call(
        &mut c,
        2,
        "complete.slash",
        json!({"text": "/", "session_id": rt}),
    )
    .await;
    assert_eq!(all["result"]["items"].as_array().unwrap().len(), 3, "{all}");
    let none = call(
        &mut c,
        3,
        "complete.slash",
        json!({"text": "/zzz", "session_id": rt}),
    )
    .await;
    assert_eq!(none["result"]["items"], json!([]), "{none}");
    let plain = call(
        &mut c,
        4,
        "complete.slash",
        json!({"text": "hello", "session_id": rt}),
    )
    .await;
    assert_eq!(plain["result"], json!({"items": []}), "{plain}");
    // The argument stage has nothing to offer; the replacement starts after the space.
    let arg = call(
        &mut c,
        5,
        "complete.slash",
        json!({"text": "/personality ", "session_id": rt}),
    )
    .await;
    assert_eq!(
        arg["result"],
        json!({"items": [], "replace_from": 13}),
        "{arg}"
    );
}
