// The files as VS Code has them: what is typed and not saved counts, and a change can be undone.

import * as fs from "node:fs/promises";
import * as path from "node:path";
import * as vscode from "vscode";

async function real(p: string): Promise<string> {
  return fs.realpath(p).catch(() => p);
}

/** The open document of a file; the agent names files by their real path, a folder may be a link. */
async function opened(file: string): Promise<vscode.TextDocument | undefined> {
  const wanted = await real(file);
  for (const d of vscode.workspace.textDocuments) {
    if (d.uri.scheme !== "file" || d.isClosed) continue;
    if (path.basename(d.uri.fsPath) === path.basename(file) && (await real(d.uri.fsPath)) === wanted) return d;
  }
  return undefined;
}

export async function read(file: string): Promise<string> {
  const doc = await opened(file);
  if (doc) return doc.getText();
  // Not UTF-8: refused, neo then looks at the bytes itself.
  return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(await fs.readFile(file));
}

export async function write(file: string, text: string): Promise<void> {
  const doc = await opened(file);
  if (!doc) {
    await vscode.workspace.fs.writeFile(vscode.Uri.file(file), new TextEncoder().encode(text));
    return;
  }
  const edit = new vscode.WorkspaceEdit();
  const all = new vscode.Range(doc.positionAt(0), doc.positionAt(doc.getText().length));
  edit.replace(doc.uri, all, text);
  if (!(await vscode.workspace.applyEdit(edit))) throw new Error("VS Code refused the change");
  if (!(await doc.save())) throw new Error("the file could not be saved");
}
