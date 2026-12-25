import { expect, it } from "vitest";
import { navParams } from "./urlSelection";

it("reads a navigation to the open page only", () => {
  const here = "http://h:1/settings/?tab=mcp";
  expect(navParams("/settings/?tab=plugins", here)?.get("tab")).toBe("plugins");
  expect(navParams("/settings?tab=plugins", here)?.get("tab")).toBe("plugins");
  expect(navParams("/artifacts/?id=a", here)).toBeNull();
  expect(navParams("https://other/settings/?tab=x", here)).toBeNull();
});
