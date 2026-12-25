import { describe, expect, it } from "vitest";
import { followUpdate, waitForServer, type UpdateRun } from "./restart";

const seq = (states: boolean[]) => {
  let i = 0;
  return async (): Promise<boolean> => states[Math.min(i++, states.length - 1)] === true;
};
const fast = { every: 1, sleep: async () => undefined };

describe("waitForServer", () => {
  it("rend vrai quand le serveur tombe puis revient", async () => {
    expect(await waitForServer(seq([true, true, false, false, true]), { ...fast, downWithin: 10, upWithin: 10 })).toBe(true);
  });
  it("rend faux s'il ne tombe jamais", async () => {
    expect(await waitForServer(seq([true]), { ...fast, downWithin: 5, upWithin: 5 })).toBe(false);
  });
  it("rend faux s'il ne revient pas", async () => {
    expect(await waitForServer(seq([true, false]), { ...fast, downWithin: 5, upWithin: 5 })).toBe(false);
  });
});

describe("followUpdate", () => {
  const runs = (states: Array<UpdateRun | null>) => {
    let i = 0;
    return async (): Promise<UpdateRun> => {
      const s = states[Math.min(i++, states.length - 1)];
      if (!s) throw new Error("hors ligne");
      return s;
    };
  };
  const old = { version: "1.0.0", running: true };
  it("attend la fin, serveur arrêté compris", async () => {
    const seen = runs([old, null, null, { version: "1.1.0", running: true }, { version: "1.1.0", running: false }]);
    expect(await followUpdate("1.0.0", seen, fast)).toBe("updated");
  });
  it("rend l'erreur de l'installateur", async () => {
    await expect(followUpdate("1.0.0", runs([old, { version: "1.0.0", running: false, failed: "plus de place" }]), fast)).rejects.toThrow("plus de place");
  });
  it("dit que rien n'a changé, ou que rien n'aboutit", async () => {
    expect(await followUpdate("1.0.0", runs([{ version: "1.0.0", running: false }]), fast)).toBe("same");
    expect(await followUpdate("1.0.0", runs([null]), { ...fast, within: 5 })).toBe(null);
  });
});
