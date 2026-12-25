// The `terminal/*` methods: commands the agent runs once they are approved, their output kept and followed.

import { spawn, type ChildProcess } from "node:child_process";
import { StringDecoder } from "node:string_decoder";

import { RpcError, type Json } from "./rpc";

interface Exit {
  exitCode: number | null;
  signal: string | null;
}

interface Running {
  child: ChildProcess;
  output: string;
  truncated: boolean;
  exit?: Exit;
  done: Promise<Exit>;
}

const LIMIT = 1024 * 1024;

export class Terminals {
  private all = new Map<string, Running>();
  private next = 0;

  /** `onOutput`: more output of a terminal, for the panel. */
  constructor(private readonly onOutput: (id: string, text: string) => void) {}

  create(p: Json): { terminalId: string } {
    const id = `terminal-${++this.next}`;
    const limit = Math.min(Number(p.outputByteLimit) || LIMIT, LIMIT);
    const env = { ...process.env };
    for (const e of p.env ?? []) env[e.name] = e.value;
    const child = spawn(p.command, p.args ?? [], {
      cwd: p.cwd,
      env,
      stdio: ["ignore", "pipe", "pipe"],
      detached: process.platform !== "win32", // a group of its own, so all of it can be killed
    });
    const add = (text: string) => {
      if (!text) return;
      t.output += text;
      if (Buffer.byteLength(t.output) > limit) {
        // The end is what matters; never in the middle of a character.
        const b = Buffer.from(t.output).subarray(-limit);
        let from = 0;
        while (from < b.length && (b[from] & 0xc0) === 0x80) from++;
        t.output = b.subarray(from).toString("utf8");
        t.truncated = true;
      }
      this.onOutput(id, text);
    };
    const done = new Promise<Exit>((ok) => {
      child.on("error", (e) => {
        add(`${e.message}\n`);
        ok({ exitCode: 127, signal: null });
      });
      child.on("close", (exitCode, signal) => ok({ exitCode, signal }));
    });
    const t: Running = { child, output: "", truncated: false, done };
    for (const s of [child.stdout, child.stderr]) {
      const decoder = new StringDecoder("utf8");
      s?.on("data", (d: Buffer) => add(decoder.write(d)));
      s?.on("end", () => add(decoder.end()));
    }
    void done.then((e) => (t.exit = e));
    this.all.set(id, t);
    return { terminalId: id };
  }

  output(p: Json): Json {
    const t = this.get(p);
    return { output: t.output, truncated: t.truncated, exitStatus: t.exit ?? null };
  }

  wait(p: Json): Promise<Exit> {
    return this.get(p).done;
  }

  kill(p: Json): void {
    this.stop(this.get(p));
  }

  release(p: Json): void {
    this.stop(this.get(p));
    this.all.delete(p.terminalId);
  }

  releaseAll(): void {
    for (const t of this.all.values()) this.stop(t);
    this.all.clear();
  }

  private get(p: Json): Running {
    const t = this.all.get(p.terminalId);
    if (!t) throw new RpcError(-32602, "unknown terminalId");
    return t;
  }

  private stop(t: Running): void {
    if (!t.child.pid) return;
    try {
      // The group, even when the shell is gone: what it left in the background goes too.
      if (process.platform === "win32") t.child.kill();
      else process.kill(-t.child.pid, "SIGKILL");
    } catch {
      // already gone
    }
  }
}
