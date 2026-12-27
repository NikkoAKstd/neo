// The process `neo acp` and the protocol spoken with it; nothing here knows VS Code.

import { spawn, type ChildProcess } from "node:child_process";
import * as path from "node:path";

import { Peer, RpcError, type Json } from "./rpc";
import { Terminals } from "./terminals";

export interface Launch {
  command: string;
  args: string[];
  cwd: string;
}

/** What the agent asks of the editor. */
export interface Editor {
  readFile(path: string): Promise<string>;
  writeFile(path: string, text: string): Promise<void>;
  /** The `optionId` picked, `undefined`: no answer. */
  permission(session: string, call: Json, options: Json[]): Promise<string | undefined>;
  /** A question with free text or several choices (`_neo/ask`), `undefined`: no answer. */
  ask(session: string, question: Json): Promise<string | undefined>;
  update(session: string, update: Json): void;
  output(terminal: string, text: string): void;
  log(text: string): void;
  /** The process ended by itself. */
  ended(why: string): void;
}

export class Agent {
  private child: ChildProcess | undefined;
  private peer: Peer | undefined;
  private readonly terminals: Terminals;
  private stopping = false;
  capabilities: Json = {};

  constructor(
    private readonly launch: Launch,
    private readonly editor: Editor,
  ) {
    this.terminals = new Terminals((id, text) => editor.output(id, text));
  }

  async start(version: string): Promise<void> {
    const { command, args, cwd } = this.launch;
    this.editor.log(`$ ${[command, ...args].join(" ")}`);
    const child = spawn(command, args, { cwd, stdio: ["pipe", "pipe", "pipe"] });
    this.child = child;
    const peer = new Peer(child.stdout, child.stdin, {
      request: (m, p) => this.answer(m, p),
      notify: (m, p) => {
        if (m === "session/update") this.editor.update(p.sessionId, p.update);
      },
    });
    this.peer = peer;
    let last = "";
    child.stderr.on("data", (d: Buffer) => {
      last = d.toString("utf8").trim() || last;
      this.editor.log(d.toString("utf8").trimEnd());
    });
    const over = (why: string) => {
      peer.close(new Error(why));
      this.terminals.releaseAll();
      if (!this.stopping) this.editor.ended(why);
      this.stopping = true;
    };
    child.on("error", (e: NodeJS.ErrnoException) =>
      over(e.code === "ENOENT" ? `\`${command}\` was not found` : e.message),
    );
    child.on("close", (code) => over(last.split("\n").pop() || `neo ended (code ${code})`));
    const r = await peer.request("initialize", {
      protocolVersion: 1,
      clientInfo: { name: "neo-vscode", title: "VS Code", version },
      clientCapabilities: {
        fs: { readTextFile: true, writeTextFile: true },
        terminal: true,
        auth: { terminal: true },
        _meta: { neo: { ask: true } },
      },
    });
    if (r.protocolVersion !== 1) throw new Error("this version of neo speaks another protocol: update it");
    this.capabilities = r.agentCapabilities ?? {};
  }

  request(method: string, params: Json): Promise<Json> {
    if (!this.peer) return Promise.reject(new Error("neo is not running"));
    return this.peer.request(method, params);
  }

  cancel(sessionId: string): void {
    this.peer?.notify("session/cancel", { sessionId });
  }

  stop(): void {
    this.stopping = true;
    this.terminals.releaseAll();
    this.child?.stdin?.end();
    const child = this.child;
    // It leaves by itself once its input is closed; not when a turn is stuck.
    const late = setTimeout(() => child?.kill(), 3000);
    child?.once("close", () => clearTimeout(late));
  }

  /** neo keeps to the folder by itself; the editor does not take its word for it. */
  private inside(p: Json): string {
    const file = String(p.path ?? "");
    const rel = path.relative(this.launch.cwd, file);
    if (!path.isAbsolute(file) || !rel || rel.split(path.sep)[0] === ".." || path.isAbsolute(rel)) {
      throw new RpcError(-32602, "this path is outside the open folder");
    }
    return file;
  }

  private async answer(method: string, p: Json): Promise<Json> {
    switch (method) {
      case "fs/read_text_file":
        return { content: slice(await this.editor.readFile(this.inside(p)), p.line, p.limit) };
      case "fs/write_text_file":
        await this.editor.writeFile(this.inside(p), String(p.content ?? ""));
        return {};
      case "session/request_permission": {
        const optionId = await this.editor.permission(p.sessionId, p.toolCall, p.options ?? []);
        return { outcome: optionId ? { outcome: "selected", optionId } : { outcome: "cancelled" } };
      }
      case "_neo/ask": {
        const answer = await this.editor.ask(p.sessionId, p);
        return answer ? { answer } : { outcome: "cancelled" };
      }
      case "terminal/create":
        return this.terminals.create(p);
      case "terminal/output":
        return this.terminals.output(p);
      case "terminal/wait_for_exit":
        return this.terminals.wait(p);
      case "terminal/kill":
        this.terminals.kill(p);
        return {};
      case "terminal/release":
        this.terminals.release(p);
        return {};
      default:
        throw new RpcError(-32601, `method not found: ${method}`);
    }
  }
}

/** `limit` lines from `line` (from 1), as the protocol asks for a part of a file. */
export function slice(text: string, line?: number, limit?: number): string {
  if (!line && !limit) return text;
  const from = Math.max((line ?? 1) - 1, 0);
  const lines = text.split(/(?<=\n)/);
  return lines.slice(from, limit ? from + limit : undefined).join("");
}
