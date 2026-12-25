import { describe, expect, it } from "vitest";
import { filesLine, groupByFile, parseMessage } from "./rollback";

const cp = (hash: string, message: string, timestamp: string) => ({ hash, message, timestamp });

describe("parseMessage", () => {
  it("reads the tool and the path", () => {
    expect(parseMessage("write_file: src/a.rs")).toEqual({ tool: "write_file", path: "src/a.rs" });
    expect(parseMessage("nothing here")).toBeNull();
    expect(parseMessage("write_file: ")).toBeNull();
  });
});

describe("groupByFile", () => {
  it("keeps the oldest snapshot of a file and counts its writes", () => {
    const g = groupByFile([
      cp("c3", "patch_file: a.rs", "2026-01-01T10:02:00Z"),
      cp("c1", "write_file: a.rs", "2026-01-01T10:00:00Z"),
      cp("c2", "write_file: b.rs", "2026-01-01T10:01:00Z"),
    ]);
    expect(g.map((f) => f.path)).toEqual(["a.rs", "b.rs"]);
    expect(g[0]).toMatchObject({ hash: "c1", tool: "write_file", writes: 2, last: "2026-01-01T10:02:00Z" });
  });
  it("orders ids numerically and skips unreadable rows", () => {
    const g = groupByFile([cp("c10", "write_file: a", "t2"), cp("c9", "write_file: a", "t1"), cp("c1", "???", "t0")]);
    expect(g).toHaveLength(1);
    expect(g[0]?.hash).toBe("c9");
  });
});

describe("filesLine", () => {
  it("agrees in number", () => {
    expect(filesLine(0)).toBe("Aucun fichier modifié");
    expect(filesLine(1)).toBe("1 fichier modifié");
    expect(filesLine(3)).toBe("3 fichiers modifiés");
  });
});
