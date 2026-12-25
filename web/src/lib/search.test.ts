import { expect, test } from "vitest";
import { withFound } from "./palette";
import { documentHits, hits } from "./search";

const found = {
  conversations: [{ id: "c1", title: "", snippet: "le >>>bail<<<", source: "desktop", archived: false, at: 1 }],
  artifacts: [{ id: "a 1", title: "Lettre", kind: "markdown", snippet: "", at: 1 }],
  tasks: [{ id: "t1", board: "maison", title: "Résilier", status: "ready", snippet: ">>>bail<<<", at: 1 }],
  memories: [{ file: "USER.md", profile: "default", snippet: "Son >>>bail<<< finit en mars" }],
};

test("chaque résultat mène à sa page", () => {
  const [c, a, t, m] = hits(found);
  expect(c).toMatchObject({ id: "s:c1", label: "c1", snippet: "le >>>bail<<<" });
  expect(c!.href).toBeUndefined();
  expect(a!.href).toBe("/artifacts/?id=a+1");
  expect(t).toMatchObject({ hint: "maison", href: "/kanban/?board=maison&id=t1" });
  expect(m).toMatchObject({ label: "Son bail finit en mars", hint: "", href: "/memory/?tab=USER.md&profile=default" });
  const [d] = documentHits([{ project_id: "p1", project: "Appartement", path: "documents/bail mars.pdf", page: 3, snippet: "x" }]);
  expect(d).toMatchObject({ label: "bail mars.pdf", hint: "Appartement · p. 3", href: "/projects/?id=p1" });
});

test("les résultats passent avant les lettres éparses, sans doublon", () => {
  const e = (id: string, label: string) => ({ id, label, group: "g" });
  const own = [e("x", "Barre d'outils à gauche, simple"), e("go", "Bail"), e("s:1", "Mon bail")];
  const out = withFound(own, [{ ...e("s:1", "Mon bail"), group: "trouvé" }, { ...e("m:1", "rien à voir"), group: "trouvé" }], "bail");
  expect(out.map((x) => [x.id, x.group])).toEqual([["go", "g"], ["s:1", "trouvé"], ["m:1", "trouvé"], ["x", "g"]]);
  expect(withFound(own, [], "").length).toBe(3);
});
