import { describe, expect, it } from "vitest";
import { connectorFiles } from "./connectorFiles";

describe("the files a connector sent back", () => {
  it("reads the saved paths, images apart, once each", () => {
    const out = connectorFiles("ok\n[file saved to connectors/crm/1-1-chart.png (12 bytes)]\n[file saved to connectors/crm/1-2-report.pdf (3 bytes)]\n[file saved to connectors/crm/1-1-chart.png (12 bytes)]");
    expect(out).toEqual([
      { path: "connectors/crm/1-1-chart.png", name: "1-1-chart.png", image: true },
      { path: "connectors/crm/1-2-report.pdf", name: "1-2-report.pdf", image: false },
    ]);
  });

  it("never leaves the folder of the connectors", () => {
    expect(connectorFiles("[file saved to connectors/../x.png (1 bytes)] [file saved to connectors/a/.. (1 bytes)] [file saved to /etc/passwd (1 bytes)]")).toEqual([]);
  });
});
