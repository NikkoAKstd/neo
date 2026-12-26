import { afterEach, describe, expect, it } from "vitest";
import { codeNotice, codeReady, codeText, draftReady, emptyRow, isUnpushed, makesBranch, parseHosts, pastedRows, pullAsked, pullLabel, repoPath, readRows, rowsOf, shortRepo, pullNotice, watchText } from "./code";
import { _setLocaleForTest } from "./i18n";
import { doctorText } from "./serverText";

afterEach(() => _setLocaleForTest("fr"));

describe("mode Code", () => {
  it("turns a pasted .env file into rows, and leaves any other text alone", () => {
    expect(pastedRows('# note\nNODE_ENV=test\n\nexport URL="http://x/?a=b"\nEMPTY=\n')).toEqual([
      { key: "NODE_ENV", value: "test" },
      { key: "URL", value: "http://x/?a=b" },
      { key: "EMPTY", value: "" },
    ]);
    expect(pastedRows("NODE_ENV")).toBeNull();
    expect(pastedRows("")).toBeNull();
  });

  it("keeps a stored secret without its value, and asks for it again when it is renamed", () => {
    const rows = rowsOf({ variables: { MODE: "test" }, secrets: ["API_KEY"] });
    expect(readRows([...rows, emptyRow()])).toEqual({ variables: { MODE: "test" }, secrets: { API_KEY: null }, error: null });
    const renamed = rows.map((r) => (r.kept ? { ...r, key: "TOKEN" } : r));
    expect(readRows(renamed).error).toContain("TOKEN");
    expect(readRows(renamed.map((r) => (r.kept ? { ...r, value: "longEnough" } : r))).secrets).toEqual({ TOKEN: "longEnough" });
  });

  it("says in French why a secret cannot be kept", () => {
    expect(codeText("no key configured (set vault.key_file or the NEO_VAULT_KEY environment variable)")).toContain("pas de clé");
    expect(codeText("not pushed: .env holds a secret of the environment; take it out of the commits first")).toContain(".env contient un secret");
  });

  it("says what to do when the tool daemon cannot isolate, for old sessions too", () => {
    const now = codeText("the tool service may not cut neo's own git off from the network (its unit or the kernel refuses): on the server, run sudo ./install.sh update --tools-namespaces allow");
    expect(now).toContain("--tools-namespaces allow");
    expect(now).toContain("n'a pas le droit");
    expect(codeText("cannot start /bin/sh with the network isolation the policy requires (Operation not permitted (os error 1)); the tool daemon may not")).toBe(now);
    expect(doctorText("code mode: git is not installed where the tools run")).toBe("mode Code\u00a0: git n'est pas installé sur la machine où tournent les outils.");
  });

  it("refuses the rows the server would refuse", () => {
    const row = (key: string, value: string, secret = false) => ({ key, value, secret });
    expect(readRows([row("", "x")]).error).toBeTruthy();
    expect(readRows([row("1A", "x")]).error).toContain("1A");
    expect(readRows([row("A", "x"), row("A", "longEnough", true)]).error).toContain("deux fois");
    expect(readRows([row("PIN", "1234", true)]).error).toContain("trop court");
  });

  it("reads hosts however they are separated, once each", () => {
    expect(parseHosts("a.com, b.com\n@npm  a.com")).toEqual(["a.com", "b.com", "@npm"]);
  });

  it("knows when Neo works on a branch of its own", () => {
    expect(makesBranch({ repo: "a/b", branch: "main", guarded: ["main"] })).toBe(true);
    expect(makesBranch({ repo: "a/b", branch: "feature", guarded: ["main"] })).toBe(false);
    expect(draftReady({ repo: "a/b", branch: "main" })).toBe(false);
    expect(draftReady({ repo: "a/b", branch: "main", environment: "e_1" })).toBe(true);
  });

  it("starts as soon as one forge answers", () => {
    const f = { forge: "github" as const, access: null, account: null, error: null, can_sign_in: false, secret_names: [], web_url: "" };
    const lab = { ...f, forge: "gitlab" as const, access: "secret" as const };
    expect(codeReady({ enabled: true, forges: [f, lab] })).toBe(true);
    expect(codeReady({ enabled: true, forges: [f, { ...lab, error: "no" }] })).toBe(false);
    expect(codeReady(null)).toBe(false);
  });

  it("names a repository and a pull request shortly", () => {
    expect(shortRepo("acme/app")).toBe("app");
    expect(shortRepo("gitlab:acme/shop/app")).toBe("app");
    expect([repoPath("acme/app"), repoPath("gitlab:acme/shop/app")]).toEqual(["acme/app", "acme/shop/app"]);
    expect(pullAsked(" https://github.com/acme/app/pull/12/files?w=1 ")).toBe("acme/app#12");
    expect(pullAsked("https://gitlab.com/acme/shop/app/-/merge_requests/12")).toBe("acme/shop/app!12");
    expect(pullAsked("gitlab:acme/shop/app!12")).toBe("acme/shop/app!12");
    expect(["acme/app", "#12", "acme/app#x", "https://github.com/acme/app"].map(pullAsked)).toEqual([null, null, null, null]);
    expect(pullLabel("https://github.com/acme/app/pull/12")).toBe("PR #12");
    expect(pullLabel("https://gitlab.com/acme/shop/app/-/merge_requests/12")).toBe("MR !12");
    expect(pullLabel(null)).toBeNull();
  });

  it("says the refusals of the server in the language of the interface", () => {
    expect(codeText("acme/app has no branch nope")).toBe("acme/app n'a pas de branche nope.");
    expect(codeText("no GitHub access: sign in with GitHub, or set the secret GITHUB_TOKEN or GH_TOKEN")).toBe("Pas d'accès à GitHub\u00a0: connectez-vous, ou posez le secret GITHUB_TOKEN ou GH_TOKEN.");
    expect(codeText("something new")).toBe("something new");
    expect(codeText("GitLab said something new")).toBe("GitLab said something new");
    expect(codeText("GitLab refused the token: it is wrong, expired or revoked")).toBe("GitLab refuse le jeton\u00a0: il est faux, expiré ou révoqué.");
    expect(codeText("no GitLab access: sign in with GitLab, or set the secret GITLAB_TOKEN")).toBe("Pas d'accès à GitLab\u00a0: connectez-vous, ou posez le secret GITLAB_TOKEN.");
    expect(codeText("no access to GitHub or GitLab: sign in, or set the secret GITHUB_TOKEN or GH_TOKEN or GITLAB_TOKEN")).toBe("Pas d'accès à GitHub ni à GitLab\u00a0: connectez-vous, ou posez le secret GITHUB_TOKEN ou GH_TOKEN ou GITLAB_TOKEN.");
    expect(codeText("the sign-in with GitLab has ended: sign in again")).toBe("La connexion à GitLab est terminée\u00a0: reconnectez-vous.");
    expect(codeText("gitlab:acme/shop/app has no branch nope")).toBe("acme/shop/app n'a pas de branche nope.");
    expect(codeText("this merge request is closed")).toBe("Cette MR est fermée.");
    const refusal = "unpushed work: 2 file(s) not committed, 1 commit(s) not pushed";
    expect(isUnpushed(refusal)).toBe(true);
    expect(codeText(refusal)).toBe("2 fichiers sans commit, 1 commit non poussé.");
    expect(codeText("unpushed work: 0 file(s) not committed, 1 commit(s) not pushed")).toBe("1 commit non poussé.");
  });
  it("reconnaît le message du suivi, et lui seul", () => {
    expect(pullNotice("[Pull request #7] The checks failed on `abc1234`: `test`. New comments: r12.\n\nRead")).toEqual({ pull: "PR #7", what: "contrôles en échec, nouveaux commentaires" });
    expect(codeNotice("[Merge request !7] New comments: n12.")).toBe("MR !7\u00a0: nouveaux commentaires");
    expect(pullNotice("[Pull request #7] tu peux regarder ?")).toBeNull();
    expect(pullNotice("Voir [Pull request #7] The checks failed on `a`")).toBeNull();
  });
  it("présente l'issue confiée sans la prendre pour un message", () => {
    expect(codeNotice("[Issue #12] Someone who can write to this repository asked you to handle this issue.\n\nRead")).toBe("Issue #12\u00a0: confiée à Neo par son étiquette");
    expect(codeNotice("[Issue #12] tu peux regarder ?")).toBeNull();
    expect(codeNotice("[Pull request #7] New comments: r1.")).toBe("PR #7\u00a0: nouveaux commentaires");
    expect(codeText("10 sessions were opened for issues in the last 24 hours (code.issues.max_per_day): the next ones wait")).toContain("10 sessions ont été ouvertes");
  });
  it("dit où en est une PR suivie", () => {
    const w = { state: "watching" as const, auto: false, passed: 3, failing: 1, pending: 0, ignored: 0, rounds: 1, max_rounds: 5, error: "", checked_at: 0 };
    expect(watchText(w, "PR")).toBe("1 contrôle en échec, 3 réussis.");
    expect(watchText({ ...w, passed: 0, failing: 0 }, "PR")).toBe("aucun contrôle pour l'instant.");
    expect(watchText({ ...w, error: "GitHub did not answer in time" }, "PR")).toContain("GitHub n'a pas répondu à temps.");
    expect(watchText({ ...w, state: "paused" }, "PR")).toContain("5 tours sans vous");
    expect(watchText({ ...w, state: "merged" }, "MR")).toBe("La MR est fusionnée.");
  });
});
