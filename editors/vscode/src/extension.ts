// Neo in VS Code: the commands, and the panel they drive.

import * as vscode from "vscode";

import { Chat } from "./chat";
import { DIFF_SCHEME, diffs } from "./diffs";

export function activate(context: vscode.ExtensionContext): void {
  const log = vscode.window.createOutputChannel("Neo");
  const version = String(context.extension.packageJSON.version);
  const chat = new Chat(context.extensionUri, version, log);
  const on = (name: string, run: (...a: any[]) => unknown) =>
    context.subscriptions.push(vscode.commands.registerCommand(name, run));
  context.subscriptions.push(
    log,
    chat,
    vscode.window.registerWebviewViewProvider("neo.chat", chat, {
      webviewOptions: { retainContextWhenHidden: true },
    }),
    vscode.workspace.registerTextDocumentContentProvider(DIFF_SCHEME, diffs),
  );
  on("neo.new", () => chat.fresh());
  on("neo.history", () => chat.history());
  on("neo.sendSelection", () => chat.addSelection());
  on("neo.addFile", (uri?: vscode.Uri) => chat.addFile(uri));
  on("neo.focus", () => chat.focus());
  on("neo.stop", () => chat.stop());
  on("neo.setup", () => chat.setup());
  on("neo.restart", () => chat.restart());
  on("neo.log", () => log.show());
}

export function deactivate(): void {}
