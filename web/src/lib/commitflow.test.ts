import { describe, expect, it } from "vitest";
import { fallbackMessage, relativeTo, splitByRepo } from "./commitflow";

describe("commitflow", () => {
  it("relativise sous la racine, refuse ce qui est dehors", () => {
    expect(relativeTo("/host/proj", "/host/proj/src/a.rs")).toBe("src/a.rs");
    expect(relativeTo("/host/proj/", "/host/proj/a.rs")).toBe("a.rs");
    expect(relativeTo("/host/proj", "/host/other/a.rs")).toBeNull();
    expect(relativeTo("/host/proj", "/host/project/a.rs")).toBeNull();
    expect(relativeTo("/host/proj", "/host/proj")).toBeNull();
    expect(relativeTo("/host/proj", "src/a.rs")).toBe("src/a.rs");
    expect(relativeTo("/host/proj", "./a.rs")).toBe("a.rs");
  });
  it("sépare les fichiers du dépôt des autres, sans doublon", () => {
    expect(splitByRepo("/host/p", ["/host/p/a", "/host/p/a", "/host/q/b", "c"])).toEqual({ rel: ["a", "c"], skipped: ["/host/q/b"] });
  });
  it("garde un message de repli lisible", () => {
    expect(fallbackMessage(["a.rs"])).toBe("Modifie a.rs");
    expect(fallbackMessage(["a", "b"])).toBe("Modifie 2 fichiers");
  });
});
