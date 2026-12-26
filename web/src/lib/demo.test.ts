import { describe, expect, it } from "vitest";
import { sessionLabel } from "./sessions";
import { firstChoices, keptSteps, withImage, splitDemo, stepText, type DemoStep } from "./demo";

const step = (act: DemoStep["act"], more: Partial<DemoStep> = {}): DemoStep => ({ act, times: 1, app: "Calc", title: "ventes", secret: false, ...more });

// L'interface pose des espaces insécables avant la ponctuation haute.
const plain = (t?: string) => t?.replace(/[\u00a0\u202f]/g, " ");

describe("une démonstration", () => {
  it("dit chaque geste", () => {
    expect(stepText(step({ action: "click", count: 2 }))).toBe("Double-clic");
    expect(stepText(step({ action: "click", button: "right" }))).toBe("Clic droit");
    expect(stepText(step({ action: "key", keys: "Tab" }, { times: 3 }))).toBe("Touche Tab × 3");
    expect(stepText(step({ action: "scroll", direction: "up" }))).toBe("Défiler vers le haut");
    expect(plain(stepText(step({ action: "type", text: "Total" })))).toBe("Écrire « Total »");
    expect(stepText(step({ action: "type", text: "secret" }), true)).not.toContain("secret");
  });

  it("cache d'elle-même un mot de passe, et n'envoie que ce qui est gardé", () => {
    const steps = [step({ action: "click" }), step({ action: "type", text: "Tr0ub4dor&3" }, { secret: true }), step({ action: "click" })];
    const c = firstChoices(steps);
    expect([0, 2].map((n) => withImage(steps, c, n))).toEqual([true, false]);
    c[0]!.keep = false;
    expect(keptSteps(steps, c)).toEqual([{ n: 1, hide: true, image: true }, { n: 2, hide: false, image: false }]);
    c[2]!.image = true;
    expect(keptSteps(steps, c)[1]!.image).toBe(true);
    c[2]!.image = undefined;
    c[1] = { keep: false, hide: false };
    expect(withImage(steps, c, 2)).toBe(false);
  });

  it("se replie dans la bulle", () => {
    const d = splitDemo("Ajouter un total\n\n[DEMONSTRATION: 4 steps the person did…]\n1. click\n[END OF THE DEMONSTRATION]");
    expect(d.body).toBe("Ajouter un total");
    expect(plain(d.demo?.label)).toBe("Démonstration : 4 étapes");
    expect(d.demo?.text).toContain("1. click");
    const row = { id: "s1", title: null, preview: "Ajouter un total\n\n[DEMONSTRATION: 4 steps the pers", last_active: 0, message_count: 1 };
    expect(sessionLabel(row)).toBe("Ajouter un total");
    expect(splitDemo("Bonjour")).toEqual({ body: "Bonjour" });
  });
});
