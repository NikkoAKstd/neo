import { expect, test } from "vitest";
import { copyBody } from "./shares";

test("a copy holds the messages and answers of the link, nothing else", () => {
  const body = copyBody({ title: "Lease", created_at: 1, expires_at: 2, messages: [{ role: "user", text: "Notice?", at: 10 }, { role: "assistant", text: "Three months.", at: 11 }] }, "copy-1");
  expect(body.sessions).toEqual([{ id: "copy-1", title: "Lease", messages: [{ role: "user", content: "Notice?", timestamp: 10 }, { role: "assistant", content: "Three months.", timestamp: 11 }] }]);
});
