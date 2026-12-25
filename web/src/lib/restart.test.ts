import { describe, expect, it } from "vitest";
import { waitForServer } from "./restart";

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
