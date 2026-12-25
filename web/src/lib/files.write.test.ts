import { expect, it, vi } from "vitest";
import { isDocumentName, isImageName, writeIfSame } from "./files";

it("never writes over a file that changed since it was read", async () => {
  const write = vi.fn(async () => undefined);
  expect(await writeIfSame(async () => "agent", "a", write)).toBe(false);
  expect(write).not.toHaveBeenCalled();
  expect(await writeIfSame(async () => "a", "a", write)).toBe(true);
  expect(write).toHaveBeenCalledTimes(1);
});

it("knows an image by its name", () => {
  expect(isImageName("Photo.PNG")).toBe(true);
  expect(isImageName("png.txt")).toBe(false);
  expect(isDocumentName("Devis.PDF")).toBe(true);
  expect(isDocumentName("pdf.md")).toBe(false);
});
