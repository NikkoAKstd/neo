// The two sides of a change the agent asks for, shown by the diff editor of VS Code.

import * as path from "node:path";
import * as vscode from "vscode";

export const DIFF_SCHEME = "neo-diff";
const KEPT = 200;

export interface Change {
  path: string;
  oldText?: string | null;
  newText: string;
}

class Diffs implements vscode.TextDocumentContentProvider {
  private readonly all = new Map<string, Change>();

  keep(key: string, change: Change): void {
    this.all.delete(key);
    this.all.set(key, change);
    if (this.all.size > KEPT) this.all.delete(this.all.keys().next().value as string);
  }

  provideTextDocumentContent(uri: vscode.Uri): string {
    const { key, side } = JSON.parse(uri.query);
    const c = this.all.get(key);
    return (side === "old" ? c?.oldText : c?.newText) ?? "";
  }

  private uri(key: string, side: "old" | "new", c: Change): vscode.Uri {
    // The name of the file gives the language of the document.
    return vscode.Uri.from({ scheme: DIFF_SCHEME, path: c.path, query: JSON.stringify({ key, side }) });
  }

  async open(key: string): Promise<void> {
    const c = this.all.get(key);
    if (!c) return;
    const name = path.basename(c.path);
    await vscode.commands.executeCommand(
      "vscode.diff",
      this.uri(key, "old", c),
      this.uri(key, "new", c),
      `${name} (neo)`,
      { preview: true, preserveFocus: true },
    );
  }

  /** Closes the diff editor of a change that was answered. */
  async close(key: string): Promise<void> {
    for (const tab of vscode.window.tabGroups.all.flatMap((g) => g.tabs)) {
      const i = tab.input;
      if (
        i instanceof vscode.TabInputTextDiff &&
        i.modified.scheme === DIFF_SCHEME &&
        JSON.parse(i.modified.query).key === key
      ) {
        await vscode.window.tabGroups.close(tab, true);
      }
    }
  }
}

export const diffs = new Diffs();
