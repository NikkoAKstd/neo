import { describe, expect, it } from "vitest";
import { enqueue, onTheirComputer, keyAction, toScreen, type ScreenAction } from "./screen";

const key = (k: string, m: Partial<Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey" | "altGraph", boolean>> = {}) =>
  keyAction({ key: k, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...m });

describe("the person on the agent's screen", () => {
  it("maps a point of the page to the screen, and stays inside", () => {
    const box = { left: 100, top: 50, width: 640, height: 400 };
    expect(toScreen(100, 50, box, [1280, 800])).toEqual([0, 0]);
    expect(toScreen(420, 250, box, [1280, 800])).toEqual([640, 400]);
    expect(toScreen(9999, -5, box, [1280, 800])).toEqual([1279, 0]);
  });
  it("types characters and presses combinations", () => {
    expect(key("é")).toEqual({ action: "type", text: "é" });
    expect(key("A", { shiftKey: true })).toEqual({ action: "type", text: "A" });
    expect(key(" ")).toEqual({ action: "type", text: " " });
    expect(key("s", { ctrlKey: true })).toEqual({ action: "key", keys: "ctrl+s" });
    expect(key("Z", { metaKey: true, shiftKey: true })).toEqual({ action: "key", keys: "ctrl+shift+z" });
    expect(key("Tab", { shiftKey: true })).toEqual({ action: "key", keys: "shift+Tab" });
    expect(key("ArrowUp")).toEqual({ action: "key", keys: "Up" });
    expect(key("@", { ctrlKey: true, altKey: true, altGraph: true })).toEqual({ action: "type", text: "@" });
    expect(key("+", { ctrlKey: true })).toEqual({ action: "key", keys: "ctrl+plus" });
    for (const k of ["Shift", "Dead", "Process", "AltGraph"]) expect(key(k)).toBeNull();
  });
  it("groups what follows, in order", () => {
    const all: ScreenAction[] = [
      { action: "type", text: "a" }, { action: "type", text: "b" }, { action: "key", keys: "Enter" }, { action: "type", text: "c" },
      { action: "scroll", x: 1, y: 1, direction: "down", amount: 20 }, { action: "scroll", x: 2, y: 2, direction: "down", amount: 20 },
    ];
    expect(all.reduce(enqueue, [])).toEqual([
      { action: "type", text: "ab" }, { action: "key", keys: "Enter" }, { action: "type", text: "c" },
      { action: "scroll", x: 2, y: 2, direction: "down", amount: 30 },
    ]);
    const click = { action: "click", x: 5, y: 5, button: "left" } as const;
    expect([click, { ...click, x: 7 }, { ...click, x: 40 }].reduce(enqueue, [])).toEqual([{ ...click, count: 2 }, { ...click, x: 40 }]);
  });
});

describe("onTheirComputer", () => {
  it("distingue l'ordinateur prêté du bureau isolé", () => {
    expect(onTheirComputer({ action: "click", on: "person" })).toBe(true);
    for (const a of [{ action: "click" }, { on: "desktop" }, null, undefined, "person"]) expect(onTheirComputer(a)).toBe(false);
  });
});
