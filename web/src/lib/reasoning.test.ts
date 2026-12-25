import { expect, it } from "vitest";
import type { Item } from "./conversation";
import { effective, normalizePref, withoutReasoning } from "./reasoning";
import { groupItems } from "./toolgroups";

it("suit le serveur, sauf choix de ce navigateur ; masqué faute de mieux", () => {
  expect(effective("server", "shown")).toBe("shown");
  expect(effective("collapsed", "shown")).toBe("collapsed");
  expect(effective("server", undefined)).toBe("hidden");
  expect([normalizePref("shown"), normalizePref("x"), normalizePref(null)]).toEqual(["shown", "server", "server"]);
});

it("retire les étapes qui ne sont que du raisonnement, et regroupe les outils autour", () => {
  const say = (id: number, text: string, reasoning: string, more = {}) => ({ kind: "assistant", id, text, reasoning, streaming: false, ...more });
  const tool = (id: number) => ({ kind: "tool", id, name: "read_file", status: "ok" });
  const items = [say(1, "", "je lis"), tool(2), say(3, "", "encore"), tool(4), say(5, "Voilà.", "je conclus"), say(6, "", "coupé", { interrupted: true })] as unknown as Item[];
  const left = withoutReasoning(items);
  expect(left.map((i) => i.id)).toEqual([2, 4, 5, 6]);
  expect(left.every((i) => i.kind !== "assistant" || i.reasoning === "")).toBe(true);
  expect(groupItems(left).map((b) => b.kind)).toEqual(["tools", "item", "item"]);
  expect(withoutReasoning([items[1]!])[0]).toBe(items[1]);
});
