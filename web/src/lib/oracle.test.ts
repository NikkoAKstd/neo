import { describe, expect, it } from "vitest";
import { excerpt, imapHost, reportSummary, sourceError, splitHost, systemMessage, workGroups, type OracleWork } from "./oracle";

const w = (id: number, status: OracleWork["status"]): OracleWork => ({
  id,
  session_id: `s${id}`,
  title: `t${id}`,
  project: null,
  status,
  created: true,
  rounds: 1,
  report: null,
  created_at: 0,
  updated_at: 0,
  closed_at: null,
  active: false,
});

describe("oracle", () => {
  it("groups the work board", () => {
    const g = workGroups([w(1, "running"), w(2, "waiting"), w(3, "answered"), w(4, "failed"), w(5, "done")]);
    expect(g.map((x) => x.items.map((i) => i.id))).toEqual([[2], [1], [3, 4]]);
  });

  it("recognises reports and briefs", () => {
    expect(systemMessage("Bonjour")).toBeNull();
    expect(systemMessage("[Brief du matin — 2026-12-12]\nPrépare")).toEqual({ kind: "brief", day: "2026-12-12" });
    const one = "[Rapport #3 — « Article 3 » — a répondu]\nTravail 1 · session s\n\nFait.";
    expect(systemMessage(one)).toEqual({ kind: "reports", heads: [{ n: 3, title: "Article 3", status: "a répondu" }] });
    const two = `${one}\n\n---\n\n[Rapport #4 — « Newsletter » — a échoué]\nx`;
    const m = systemMessage(two);
    expect(m?.kind === "reports" && m.heads.length).toBe(2);
    if (m?.kind === "reports") {
      expect(reportSummary(m.heads)).toBe("2 rapports · Article 3, Newsletter");
      expect(reportSummary(m.heads.slice(0, 1))).toBe("Rapport #3 · Article 3 · a répondu");
    }
  });

  it("cuts excerpts", () => {
    expect(excerpt(null)).toBe("");
    expect(excerpt("a\n\n b")).toBe("a b");
    expect(excerpt("abcdefghij", 5)).toBe("abcd…");
    expect(excerpt("**Compte rendu** : `a.md` et [lien](http://x)")).toBe("Compte rendu : a.md et lien");
  });
});

describe("les sources de la journée", () => {
  it("devinent le serveur d'une boîte, port compris", () => {
    expect(imapHost("lea@gmail.com")).toBe("imap.gmail.com");
    expect(imapHost("lea@exemple.fr")).toBe("imap.exemple.fr");
    for (const x of ["", "lea", "lea@exemple"]) expect(imapHost(x)).toBe("");
    expect(splitHost(" imap.exemple.fr:1993 ")).toEqual({ host: "imap.exemple.fr", port: 1993 });
    expect(splitHost("imap.exemple.fr")).toEqual({ host: "imap.exemple.fr" });
  });

  it("disent leur refus dans la langue de la page", () => {
    expect(sourceError(new Error("the mail server refuses: [AUTHENTICATIONFAILED] Invalid credentials"))).toContain("Invalid credentials");
    expect(sourceError(new Error("the calendar answers HTTP 404"))).toContain("HTTP 404");
    expect(sourceError(new Error("autre"))).toBe("autre");
  });
});
