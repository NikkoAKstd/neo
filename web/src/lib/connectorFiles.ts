// The files a connector sent back and neo kept in the workspace (#173), read from what the tool answered:
// `[file saved to connectors/<server>/<name> (N bytes)]`. Tested in connectorFiles.test.ts.

export type ConnectorFile = { path: string; name: string; image: boolean };

const SAVED = /\[file saved to (connectors\/[^/\s\]]+\/[^/\s\]]+) \(\d+ bytes\)\]/g;

/** At most this many are shown for one answer. */
const MOST = 12;

export function connectorFiles(output: string): ConnectorFile[] {
  const out: ConnectorFile[] = [];
  for (const [, path] of output.matchAll(SAVED)) {
    // Never a step out of the folder of the connectors.
    if (!path || path.split("/").includes("..") || out.some((f) => f.path === path)) continue;
    const name = path.slice(path.lastIndexOf("/") + 1);
    out.push({ path, name, image: /\.(png|jpe?g|gif|webp)$/i.test(name) });
    if (out.length === MOST) break;
  }
  return out;
}
