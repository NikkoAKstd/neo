// The chat: one agent process for the folder, one conversation at a time, and the panel that shows it.

import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";

import { Agent } from "./agent";
import { diffs } from "./diffs";
import * as files from "./files";
import { RpcError, type Json } from "./rpc";

/** Something of the project that goes with the next message. */
interface Piece {
  label: string;
  block: Json;
}

interface Ask {
  /** The option picked on a card, or the text of an answer. */
  resolve: (answer: string | undefined) => void;
  diff: string | undefined;
}

const AUTH_REQUIRED = -32000;
/** A turn longer than this, ended out of sight, is announced. */
const WORTH_TELLING_MS = 30_000;
/** Characters of a file or a selection sent as text; past it the agent is given the path. */
const PIECE_MAX = 100_000;

export class Chat implements vscode.WebviewViewProvider, vscode.Disposable {
  private view: vscode.WebviewView | undefined;
  /** All the panel was sent, for when it is made again. */
  private feed: Json[] = [];
  private agent: Agent | undefined;
  private starting: Promise<Agent> | undefined;
  /** Why the process ended, already shown. */
  private told: string | undefined;
  private opening: Promise<string> | undefined;
  private session: string | undefined;
  private folder = "";
  private state: Json = { modes: null, configOptions: [], commands: [], image: false };
  private pieces: Piece[] = [];
  private asks = new Map<string, Ask>();
  private busy = false;
  private nextAsk = 0;

  constructor(
    private readonly root: vscode.Uri,
    private readonly version: string,
    private readonly log: vscode.OutputChannel,
  ) {}

  // ---------------------------------------------------------------- the panel

  resolveWebviewView(view: vscode.WebviewView): void {
    this.view = view;
    const media = vscode.Uri.joinPath(this.root, "media");
    view.webview.options = { enableScripts: true, localResourceRoots: [media] };
    view.webview.onDidReceiveMessage((m) => this.receive(m));
    view.onDidDispose(() => (this.view = undefined));
    view.webview.html = this.html(view.webview, media);
  }

  private html(w: vscode.Webview, media: vscode.Uri): string {
    const nonce = crypto.randomBytes(16).toString("base64");
    const at = (f: string) => w.asWebviewUri(vscode.Uri.joinPath(media, f));
    const csp = `default-src 'none'; img-src data:; style-src ${w.cspSource}; script-src 'nonce-${nonce}'`;
    return fs
      .readFileSync(vscode.Uri.joinPath(media, "chat.html").fsPath, "utf8")
      .replace("{{csp}}", csp)
      .replace("{{style}}", String(at("chat.css")))
      .replace("{{markdown}}", String(at("markdown.js")))
      .replace("{{script}}", String(at("chat.js")))
      .replaceAll("{{nonce}}", nonce);
  }

  private post(m: Json): void {
    void this.view?.webview.postMessage(m);
  }

  /** Shown now, and again if the panel is made again. */
  private keep(m: Json): void {
    const last = this.feed.at(-1);
    const kind = m.update?.sessionUpdate;
    if (kind?.endsWith("_chunk") && last?.update?.sessionUpdate === kind && m.update.content?.type === "text") {
      last.update.content.text += m.update.content.text;
      this.post(m);
      return;
    }
    // A fan-out tells where it stands many times: the panel only needs the last one of each.
    if (kind === "tool_call_update" && m.update._meta?.neo?.fanOut) {
      const id = m.update.toolCallId;
      this.feed = this.feed.filter((f) => !(f.update?.sessionUpdate === kind && f.update.toolCallId === id));
    }
    this.feed.push(structuredClone(m));
    this.post(m);
  }

  private problem(text: string, action?: { command: string; title: string }): void {
    this.keep({ type: "problem", text, action });
  }

  private setBusy(on: boolean): void {
    this.busy = on;
    this.post({ type: "busy", on });
  }

  private showState(): void {
    this.post({ type: "state", ...this.state, pieces: this.pieces.map((p) => p.label) });
  }

  private async receive(m: Json): Promise<void> {
    switch (m.type) {
      case "ready":
        this.post({ type: "reset" });
        for (const f of this.feed) this.post(f);
        this.post({ type: "busy", on: this.busy });
        this.showState();
        if (!this.session) void this.open().catch(() => undefined);
        return;
      case "send":
        return this.send(String(m.text ?? ""), m.images ?? []);
      case "stop":
        return this.stop();
      case "answer":
        return this.answer(m.id, m.option);
      case "reply":
        return this.answer(m.id, m.answer);
      case "drop":
        this.pieces.splice(m.index, 1);
        return this.showState();
      case "mode":
        return this.change("session/set_mode", { modeId: m.value }, () => {
          this.state.modes.currentModeId = m.value;
        });
      case "option":
        return this.change("session/set_config_option", { configId: m.id, value: m.value }, (r) => {
          this.state.configOptions = r.configOptions;
        });
      case "diff":
        return diffs.open(m.key);
      case "file":
        return this.openFile(m.path, m.line);
      case "link":
        if (/^https?:\/\//.test(m.href)) await vscode.env.openExternal(vscode.Uri.parse(m.href));
        return;
      case "command":
        if (/^neo\.|^workbench\.action\.openSettings$/.test(m.command)) {
          await vscode.commands.executeCommand(m.command, ...(m.command.startsWith("neo.") ? [] : ["neo."]));
        }
    }
  }

  private async openFile(file: string, line?: number): Promise<void> {
    try {
      const at = new vscode.Position(Math.max((line ?? 1) - 1, 0), 0);
      const uri = vscode.Uri.file(path.resolve(this.folder, file));
      await vscode.window.showTextDocument(uri, { preview: true, selection: new vscode.Range(at, at) });
    } catch {
      void vscode.window.showWarningMessage(`Neo: ${file} could not be opened`);
    }
  }

  private async change(method: string, params: Json, done: (r: Json) => void): Promise<void> {
    try {
      done(await this.agent?.request(method, { sessionId: this.session, ...params }));
    } catch (e) {
      this.problem(message(e));
    }
    this.showState();
  }

  // ---------------------------------------------------------------- the agent

  private settings() {
    const c = vscode.workspace.getConfiguration("neo");
    return {
      command: c.get<string>("command")?.trim() || "neo",
      args: c.get<string[]>("arguments") ?? ["acp"],
      openDiffs: c.get<boolean>("openDiffs") ?? true,
    };
  }

  private running(): Promise<Agent> {
    this.starting ??= this.launch().catch((e) => {
      this.starting = undefined;
      const agent = this.agent;
      this.agent = undefined;
      agent?.stop();
      throw e;
    });
    return this.starting;
  }

  private async launch(): Promise<Agent> {
    const active = vscode.window.activeTextEditor?.document.uri;
    const folder =
      (active && vscode.workspace.getWorkspaceFolder(active)) ??
      vscode.workspace.workspaceFolders?.find((f) => f.uri.scheme === "file");
    if (!folder) throw new Error("open a folder first: neo works in it");
    this.folder = fs.realpathSync(folder.uri.fsPath);
    const { command, args } = this.settings();
    const agent = new Agent(
      { command, args, cwd: this.folder },
      {
        readFile: files.read,
        writeFile: files.write,
        permission: (s, call, options) => this.permission(s, call, options),
        ask: (s, q) => this.question(s, q),
        update: (s, u) => this.update(s, u),
        output: (terminal, text) => this.keep({ type: "output", terminal, text }),
        log: (t) => this.log.appendLine(t),
        ended: (why) => this.ended(agent, why),
      },
    );
    this.agent = agent;
    await agent.start(this.version);
    this.state.image = agent.capabilities.promptCapabilities?.image === true;
    return agent;
  }

  private ended(agent: Agent, why: string): void {
    if (this.agent !== agent) return;
    this.told = why;
    this.agent = undefined;
    this.starting = undefined;
    this.session = undefined;
    this.settle();
    this.setBusy(false);
    this.problem(
      why,
      why.endsWith("was not found")
        ? { command: "workbench.action.openSettings", title: "Where is neo?" }
        : { command: "neo.restart", title: "Restart" },
    );
  }

  /** The conversation, opened on first need. */
  private open(load?: string): Promise<string> {
    this.opening ??= this.start(load).finally(() => (this.opening = undefined));
    return this.opening;
  }

  private async start(load?: string): Promise<string> {
    if (this.session && !load) return this.session;
    try {
      const agent = await this.running();
      const where = { cwd: this.folder, mcpServers: [] };
      // Its past comes before the answer: the session must be known by then.
      if (load) this.session = load;
      const r = load
        ? await agent.request("session/load", { sessionId: load, ...where })
        : await agent.request("session/new", where);
      this.session = load ?? String(r.sessionId);
      this.state.modes = r.modes ?? null;
      this.state.configOptions = r.configOptions ?? [];
      this.showState();
      return this.session;
    } catch (e) {
      this.session = undefined;
      if (e instanceof RpcError && e.code === AUTH_REQUIRED) {
        this.problem(e.message, { command: "neo.setup", title: "Set up a model" });
      } else if (message(e) !== this.told) {
        this.problem(message(e));
      }
      this.told = undefined;
      throw e;
    }
  }

  private update(session: string, u: Json): void {
    // The commands come right after the session is made.
    if (u.sessionUpdate === "available_commands_update") {
      this.state.commands = u.availableCommands ?? [];
      return this.showState();
    }
    if (session !== this.session) return;
    switch (u.sessionUpdate) {
      case "current_mode_update":
        if (this.state.modes) this.state.modes.currentModeId = u.currentModeId;
        return this.showState();
      case "config_option_update":
        this.state.configOptions = u.configOptions;
        return this.showState();
      case "session_info_update":
        if (this.view && u.title) this.view.description = u.title;
        return;
      case "usage_update":
        return this.post({ type: "usage", used: u.used, size: u.size });
    }
    this.keep({ type: "update", update: this.light(u.toolCallId, u) });
  }

  /** The texts of a diff stay here: the panel only draws its lines. */
  private light(id: string, u: Json): Json {
    if (!Array.isArray(u.content)) return u;
    const content = u.content.map((c: Json, i: number) => {
      if (c.type !== "diff") return c;
      const key = `${this.session}/${id}/${i}`;
      diffs.keep(key, c);
      return { ...c, key, name: path.relative(this.folder, c.path) };
    });
    return { ...u, content };
  }

  // ---------------------------------------------------------------- the turns

  private async send(text: string, images: Json[]): Promise<void> {
    if (this.busy || (!text.trim() && !images.length && !this.pieces.length)) return;
    this.setBusy(true);
    const pieces = this.pieces;
    this.pieces = [];
    this.keep({ type: "user", text, pieces: pieces.map((p) => p.label), images: images.map((i) => i.url) });
    this.showState();
    const since = Date.now();
    try {
      const sessionId = await this.open();
      const prompt: Json[] = text.trim() ? [{ type: "text", text }] : [];
      prompt.push(...pieces.map((p) => p.block));
      for (const i of images) {
        const m = /^data:([^;,]+);base64,(.+)$/s.exec(i.url);
        if (m) prompt.push({ type: "image", mimeType: m[1], data: m[2] });
      }
      const r = await this.agent!.request("session/prompt", { sessionId, prompt });
      const why: Record<string, string> = {
        cancelled: "Stopped.",
        max_turn_requests: "Stopped: the limit of the turn was reached.",
        max_tokens: "Stopped: the answer was too long.",
        refusal: "The model refused.",
      };
      this.keep({ type: "end", note: why[r.stopReason] });
      if (r.stopReason === "end_turn" && Date.now() - since > WORTH_TELLING_MS) void this.finished();
    } catch (e) {
      // What went wrong with the process or the opening is already shown.
      if (e instanceof RpcError && e.code !== AUTH_REQUIRED && this.session) this.problem(message(e));
      this.keep({ type: "end" });
    }
    this.settle();
    this.setBusy(false);
  }

  stop(): void {
    if (this.session && this.busy) this.agent?.cancel(this.session);
    this.settle();
  }

  // ---------------------------------------------------------------- the approvals

  private async permission(session: string, raw: Json, options: Json[]): Promise<string | undefined> {
    if (session !== this.session) return undefined;
    const call = this.light(`${raw.toolCallId}/ask`, raw);
    const id = `ask-${++this.nextAsk}`;
    const diff = (call.content ?? []).find((c: Json) => c.type === "diff")?.key as string | undefined;
    const picked = new Promise<string | undefined>((resolve) => this.asks.set(id, { resolve, diff }));
    this.keep({ type: "ask", id, call, options });
    if (diff && this.settings().openDiffs) void diffs.open(diff);
    if (!this.view?.visible) void this.notify(id, call, options);
    return picked;
  }

  /** The panel is hidden: the question comes to the person. */
  private async notify(id: string, call: Json, options: Json[]): Promise<void> {
    const pick = await vscode.window.showWarningMessage(
      `Neo: ${call.title ?? "a question"}`,
      ...options.map((o) => o.name as string),
      "Show",
    );
    if (pick === "Show") return this.focus();
    const option = options.find((o) => o.name === pick);
    if (option) this.answer(id, option.optionId);
  }

  private async question(session: string, q: Json): Promise<string | undefined> {
    if (session !== this.session) return undefined;
    const id = `ask-${++this.nextAsk}`;
    const picked = new Promise<string | undefined>((resolve) => this.asks.set(id, { resolve, diff: undefined }));
    this.keep({ type: "question", id, question: q.question, choices: q.choices, multiSelect: q.multiSelect });
    if (!this.view?.visible) {
      void vscode.window.showWarningMessage(`Neo asks: ${q.question}`, "Show").then((p) => (p ? this.focus() : undefined));
    }
    return picked;
  }

  /** The end of a long turn, when the panel is not on screen. */
  private async finished(): Promise<void> {
    if (this.view?.visible) return;
    if ((await vscode.window.showInformationMessage("Neo has finished.", "Show")) === "Show") await this.focus();
  }

  private answer(id: string, option: string | undefined): void {
    const ask = this.asks.get(id);
    if (!ask) return;
    this.asks.delete(id);
    if (ask.diff) void diffs.close(ask.diff);
    this.feed = this.feed.filter((m) => m.id !== id);
    this.post({ type: "answered", id });
    ask.resolve(option);
  }

  /** The questions of a turn that is over. */
  private settle(): void {
    for (const id of [...this.asks.keys()]) this.answer(id, undefined);
  }

  // ---------------------------------------------------------------- the commands

  async focus(): Promise<void> {
    await vscode.commands.executeCommand("neo.chat.focus");
    this.post({ type: "focus" });
  }

  private clear(): void {
    this.stop();
    this.feed = [];
    this.session = undefined;
    if (this.view) this.view.description = "";
    this.post({ type: "reset" });
  }

  private async close(): Promise<void> {
    const sessionId = this.session;
    this.clear();
    if (sessionId) await this.agent?.request("session/close", { sessionId }).catch(() => undefined);
  }

  async fresh(): Promise<void> {
    await this.focus();
    await this.close();
    await this.open().catch(() => undefined);
  }

  async restart(): Promise<void> {
    this.clear();
    const agent = this.agent;
    this.agent = undefined;
    this.starting = undefined;
    agent?.stop();
    this.setBusy(false);
    await this.focus();
    await this.open().catch(() => undefined);
  }

  async history(): Promise<void> {
    try {
      const agent = await this.running();
      const remove = { iconPath: new vscode.ThemeIcon("trash"), tooltip: "Delete this conversation" };
      const list = async () => {
        const { sessions } = await agent.request("session/list", { cwd: this.folder });
        return (sessions as Json[]).map((s) => ({
          label: s.title || "Untitled",
          description: s.updatedAt ? new Date(s.updatedAt).toLocaleString() : "",
          id: s.sessionId as string,
          buttons: [remove],
        }));
      };
      const picker = vscode.window.createQuickPick<Awaited<ReturnType<typeof list>>[number]>();
      const show = async () => {
        picker.items = await list();
        picker.placeholder = picker.items.length ? "Open a conversation of this folder" : "No conversation in this folder yet";
      };
      picker.matchOnDescription = true;
      // The confirmation of a deletion hides it for a moment.
      let asking = false;
      picker.onDidHide(() => (asking ? undefined : picker.dispose()));
      picker.onDidTriggerItemButton(async ({ item }) => {
        // Gone from the terminal and the web interface too: asked first.
        asking = true;
        const sure = await vscode.window.showWarningMessage(`Delete “${item.label}”? It is deleted everywhere in neo.`, { modal: true }, "Delete");
        if (sure === "Delete") {
          await agent.request("session/delete", { sessionId: item.id }).catch((e) => void vscode.window.showErrorMessage(`Neo: ${message(e)}`));
          if (item.id === this.session) this.clear();
        }
        await show();
        picker.show();
        asking = false;
      });
      picker.onDidAccept(async () => {
        const pick = picker.selectedItems[0];
        picker.hide();
        if (!pick) return;
        await this.focus();
        await this.close();
        if (this.view) this.view.description = pick.label;
        await this.open(pick.id).catch(() => undefined);
      });
      await show();
      picker.show();
    } catch (e) {
      void vscode.window.showErrorMessage(`Neo: ${message(e)}`);
    }
  }

  setup(): void {
    const { command, args } = this.settings();
    const terminal = vscode.window.createTerminal({
      name: "Neo setup",
      shellPath: command,
      shellArgs: [...args, "--setup"],
    });
    terminal.show();
    const watch = vscode.window.onDidCloseTerminal((t) => {
      if (t !== terminal) return;
      watch.dispose();
      if (t.exitStatus?.code === 0) void this.restart();
    });
  }

  async addSelection(): Promise<void> {
    const e = vscode.window.activeTextEditor;
    if (!e || e.selection.isEmpty) return;
    const { start, end } = e.selection;
    // A selection that ends before the first character of a line does not include that line.
    const last = end.character === 0 && end.line > start.line ? end.line : end.line + 1;
    this.add(e.document.uri, e.document.getText(e.selection), start.line + 1, last);
    await this.focus();
  }

  async addFile(uri?: vscode.Uri): Promise<void> {
    const target = uri ?? vscode.window.activeTextEditor?.document.uri;
    if (target?.scheme !== "file") return;
    const text = await files.read(target.fsPath).catch(() => undefined);
    this.add(target, text);
    await this.focus();
  }

  private add(uri: vscode.Uri, text: string | undefined, from?: number, to?: number): void {
    const lines = from ? (to && to > from ? `L${from}-L${to}` : `L${from}`) : "";
    const name = vscode.workspace.asRelativePath(uri, false);
    const label = lines ? `${name}:${lines.replaceAll("L", "")}` : name;
    const where = lines ? `${uri.toString()}#${lines}` : uri.toString();
    const block =
      text !== undefined && text.length <= PIECE_MAX
        ? { type: "resource", resource: { uri: where, text } }
        : { type: "resource_link", uri: where, name };
    if (!this.pieces.some((p) => p.label === label)) this.pieces.push({ label, block });
    this.showState();
  }

  dispose(): void {
    this.settle();
    this.agent?.stop();
  }
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
