import { describe, expect, it } from "vitest";
import { Ear, level, sayable, speakable, TICK } from "./voiceChat";

/** Joue des niveaux (valeur, durée en ms) ; rend les événements avec leur instant. */
function hear(ear: Ear, parts: [number, number][]) {
  const out: [string, number][] = [];
  let t = 0;
  for (const [v, ms] of parts)
    for (let k = 0; k < ms; k += TICK) {
      const e = ear.feed(v);
      t += TICK;
      if (e) out.push([e, t]);
    }
  return out;
}

describe("l'oreille", () => {
  it("entend une phrase, hésitation comprise, et sa fin", () => {
    const got = hear(new Ear(), [[0.004, 1000], [0.1, 800], [0.004, 700], [0.1, 500], [0.004, 2000]]);
    expect(got).toEqual([["start", 1150], ["end", 4300]]);
  });

  it("ne prend pas un claquement ni un bruit de fond pour une voix", () => {
    expect(hear(new Ear(), [[0.004, 500], [0.3, 100], [0.004, 3000]])).toEqual([]);
    const ear = new Ear();
    expect(hear(ear, [[0.011, 8000], [0.02, 1000]])).toEqual([]);
    expect(hear(ear, [[0.15, 500]])).toHaveLength(1);
  });

  it("finit par envoyer un monologue", () => {
    expect(hear(new Ear(1300, 3000), [[0.1, 5000]]).map((e) => e[0])).toContain("end");
  });

  it("mesure un niveau", () => {
    expect(level(new Float32Array([0.5, -0.5]))).toBeCloseTo(0.5);
    expect(level(new Float32Array())).toBe(0);
  });
});

describe("dire une réponse", () => {
  it("laisse de côté ce qui ne se dit pas", () => {
    expect(speakable("## Bilan\n- **Fait** : voir [la page](https://a.example/x) \u2705\n- `cargo test`\n| a | b |\n|---|---|\nhttps://neo.example/long/chemin")).toBe("Bilan Fait : voir la page cargo test neo.example");
  });

  it("dit les phrases finies pendant que la réponse s'écrit, une seule fois", () => {
    const full = "J'ai relu le fichier de verrou et le test qui échoue. La cause est simple : deux écritures se croisent, et la dernière gagne. Voici le correctif.\n\n```rust\nfn a() {}\n```\n\nJe peux l'appliquer si vous voulez.";
    const said: string[] = [];
    let at = 0;
    for (let n = 1; n <= full.length; n++) {
      const r = sayable(full.slice(0, n), at, n === full.length);
      said.push(...r.say);
      at = r.at;
    }
    expect(said.join(" ")).toBe("J'ai relu le fichier de verrou et le test qui échoue. La cause est simple : deux écritures se croisent, et la dernière gagne. Voici le correctif. Je peux l'appliquer si vous voulez.");
    expect(said.length).toBeGreaterThan(2);
    expect(at).toBe(full.length);
  });

  it("attend la fin d'un bloc de code, et se tait s'il ne vient jamais", () => {
    const open = "Voici :\n```sh\nrm -rf x. Puis une phrase assez longue pour être dite à voix haute, si elle comptait.\n";
    const r = sayable(open, 0, false);
    expect(r.say).toEqual(["Voici :"]);
    expect(sayable(open, r.at, false)).toEqual({ say: [], at: r.at });
    expect(sayable(open, r.at, true)).toEqual({ say: [], at: open.length });
  });

  it("ne coupe pas une liste après son numéro", () => {
    const r = sayable("Trois points à voir dans l'ordre, sans se presser :\n1. Relire le texte de la page d'accueil avec Léa demain. ", 0, true);
    expect(r.say.join("|")).not.toMatch(/\b1\./);
  });
});
