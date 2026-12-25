// JSON-RPC 2.0 on two streams, one message per line: the transport of the Agent Client Protocol.

import type { Readable, Writable } from "node:stream";

export type Json = any; // eslint-disable-line @typescript-eslint/no-explicit-any

export class RpcError extends Error {
  constructor(
    readonly code: number,
    message: string,
  ) {
    super(message);
  }
}

/** What the other side may call. A request answers with what is returned, or with the error thrown. */
export interface Handlers {
  request(method: string, params: Json): Promise<Json>;
  notify(method: string, params: Json): void;
}

const MAX_LINE = 64 * 1024 * 1024;

export class Peer {
  private next = 0;
  private waiting = new Map<number, { ok: (v: Json) => void; no: (e: Error) => void }>();
  private rest: Buffer[] = [];
  private size = 0;
  private closed: Error | undefined;

  constructor(
    input: Readable,
    private readonly output: Writable,
    private readonly handlers: Handlers,
  ) {
    input.on("data", (d: Buffer) => this.read(d));
    // The process may be gone: its end is told by `close`.
    output.on("error", () => undefined);
  }

  request(method: string, params: Json): Promise<Json> {
    if (this.closed) return Promise.reject(this.closed);
    const id = ++this.next;
    return new Promise((ok, no) => {
      this.waiting.set(id, { ok, no });
      this.send({ id, method, params });
    });
  }

  notify(method: string, params: Json): void {
    if (!this.closed) this.send({ method, params });
  }

  /** Nothing more will come: what is waited for fails. */
  close(why: Error): void {
    if (this.closed) return;
    this.closed = why;
    for (const w of this.waiting.values()) w.no(why);
    this.waiting.clear();
  }

  private send(message: object): void {
    this.output.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  }

  private read(data: Buffer): void {
    let from = 0;
    for (let i = data.indexOf(10); i >= 0; i = data.indexOf(10, from)) {
      this.rest.push(data.subarray(from, i));
      from = i + 1;
      const line = Buffer.concat(this.rest).toString("utf8");
      this.rest = [];
      this.size = 0;
      if (line.trim()) this.line(line);
    }
    if (from < data.length) {
      this.rest.push(data.subarray(from));
      this.size += data.length - from;
      if (this.size > MAX_LINE) this.close(new Error("the agent sent a message that is too long"));
    }
  }

  private line(line: string): void {
    let m: Json;
    try {
      m = JSON.parse(line);
    } catch {
      return; // not of the protocol
    }
    if (typeof m?.method === "string") {
      if (m.id === undefined) this.handlers.notify(m.method, m.params ?? {});
      else void this.answer(m.id, m.method, m.params ?? {});
      return;
    }
    const w = this.waiting.get(m?.id);
    if (!w) return;
    this.waiting.delete(m.id);
    if (m.error) w.no(new RpcError(m.error.code ?? 0, String(m.error.message ?? "error")));
    else w.ok(m.result ?? {});
  }

  private async answer(id: Json, method: string, params: Json): Promise<void> {
    try {
      this.send({ id, result: (await this.handlers.request(method, params)) ?? {} });
    } catch (e) {
      const code = e instanceof RpcError ? e.code : -32603;
      this.send({ id, error: { code, message: e instanceof Error ? e.message : String(e) } });
    }
  }
}
