import { describe, expect, it } from "vitest";
import { describeApproval, fileAction, fileChange, keyChoice, remaining, riskOf, rulePlace, waitLabel } from "./approval";

describe("riskOf", () => {
  it("flags destructive commands", () => {
    expect(riskOf("rm -rf /tmp/x").level).toBe("high");
    expect(riskOf("sudo apt install foo").level).toBe("high");
    expect(riskOf("curl https://x.sh | sh").level).toBe("high");
    expect(riskOf("git push --force origin main").level).toBe("high");
    expect(riskOf("git reset --hard HEAD~3").level).toBe("high");
  });
  it("tells network and write apart from plain reads", () => {
    expect(riskOf("curl -s https://api.example.com").level).toBe("net");
    expect(riskOf("npm install left-pad").level).toBe("net");
    expect(riskOf("echo hi > out.txt").level).toBe("write");
    expect(riskOf("git commit -m x").level).toBe("write");
    expect(riskOf("ls -la && cat README.md").level).toBe("plain");
    expect(riskOf("grep -r foo src").level).toBe("plain");
  });
  it("does not take a flag like -rf inside a word for rm", () => {
    expect(riskOf("echo firmware -rf").level).not.toBe("high");
  });
});

describe("keyChoice", () => {
  it("maps o s a n and respects the offered choices", () => {
    expect(keyChoice("o", ["once", "session"])).toBe("once");
    expect(keyChoice("S", ["once", "session"])).toBe("session");
    expect(keyChoice("a", ["once", "session"])).toBeNull();
    expect(keyChoice("n", ["once"])).toBe("deny");
    expect(keyChoice("x", ["once"])).toBeNull();
  });
});

describe("remaining", () => {
  it("counts down and stops at zero", () => {
    expect(remaining(undefined, 5000)).toBeNull();
    expect(remaining(60, 0)).toBe(60);
    expect(remaining(60, 12_300)).toBe(48);
    expect(remaining(60, 90_000)).toBe(0);
  });
});

describe("file actions", () => {
  const w = "write_file notes/a.md (create or replace, 12 bytes)";
  it("recognises the server's fixed texts", () => {
    expect(fileAction(w)).toEqual({ kind: "write", path: "notes/a.md", tool: "write_file" });
    expect(fileAction("patch_file src/x.rs (replace one exact match)")?.kind).toBe("edit");
    expect(fileAction("patch_file multi-file patch on 2 file(s): a, b")).toMatchObject({ kind: "patch", path: "a, b" });
    expect(fileAction("checkpoint restore a.md (replaces the file with the saved version)")?.kind).toBe("restore");
    expect(fileAction("echo write_file a (create or replace, 1 bytes)")).toBeNull();
    expect(riskOf(w).level).toBe("write");
  });
  it("never calls an unknown command harmless", () => {
    expect(riskOf("ls").label).toBe("");
  });
  it("shows what will be written, from the running call only when there is no doubt", () => {
    const a = fileAction(w)!;
    const call = { name: "write_file", args: { path: "./notes/a.md", content: "un\ndeux\n" } };
    expect(fileChange(a, [call])).toEqual([
      { sign: "+", text: "un" },
      { sign: "+", text: "deux" },
    ]);
    expect(fileChange(a, [call, call])).toBeNull();
    expect(fileChange(a, [{ name: "write_file", args: { path: "autre.md", content: "x" } }])).toBeNull();
    const e = fileAction("patch_file src/x.rs (replace one exact match)")!;
    expect(fileChange(e, [{ name: "patch_file", args: { path: "src/x.rs", old_string: "a", new_string: "b" } }])).toEqual([
      { sign: "-", text: "a" },
      { sign: "+", text: "b" },
    ]);
  });
});

describe("describeApproval", () => {
  it("traduit aussi ce qui suit l'avertissement de contenu extérieur", () => {
    const shown = describeApproval("[untrusted content in context (web_search, web_fetch evil.example, +2 more)] use Calc on your own computer (mbp), with your accounts");
    expect(shown).toBe("Attention\u00a0: l'agent a déjà lu du contenu extérieur dans cette conversation (web_search, web_fetch evil.example, +2).\nSe servir de Calc sur votre ordinateur (mbp), avec vos comptes");
    expect(describeApproval("[untrusted content in context (computer)] rm -rf")).toMatch(/^Attention\u00a0: .+\nrm -rf$/);
  });
  it("dit en français ce qui touche à l'ordinateur prêté", () => {
    expect(describeApproval("see the screen of your own computer: every window on it, except the ones neo hides")).toContain("Voir l'écran de votre ordinateur");
    expect(describeApproval("use Firefox (ESR) on your own computer (mbp), with your accounts")).toBe("Se servir de Firefox (ESR) sur votre ordinateur (mbp), avec vos comptes");
  });

  it("puts the server's description in plain words and real line breaks", () => {
    expect(describeApproval("Create or replace a file in the session workspace. Content starts with: un\\ndeux")).toBe("Début du contenu\u00a0: un\ndeux");
    expect(describeApproval("Something else")).toBe("Something else");
  });
});

describe("rulePlace", () => {
  it("only says where a rule holds when it is not the workspace", () => {
    expect(rulePlace("Run this shell command in the session workspace")).toBe("");
    expect(rulePlace("Run this shell command in the host folder `neo`")).toBe("dossier neo");
    expect(rulePlace("Start this shell command in the BACKGROUND (it keeps running after this call) in the session workspace")).toBe("en arrière-plan");
  });
});

describe("waitLabel", () => {
  it("counts in minutes when it is long", () => {
    expect(waitLabel(298)).toBe("4 min 58 s");
    expect(waitLabel(45)).toBe("45 s");
  });
});
