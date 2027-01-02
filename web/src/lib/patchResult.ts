// The unified diff that `patch_file` puts after its message. Tested in patchResult.test.ts.

/** The message and the diff of a `patch_file` result, or `null` when it carries none. */
export function patchResult(out: string): { message: string; diff: string } | null {
  const at = /^--- .*\n\+\+\+ .*\n@@ /m.exec(out);
  if (!at) return null;
  return { message: out.slice(0, at.index).trimEnd(), diff: out.slice(at.index).trimEnd() };
}
