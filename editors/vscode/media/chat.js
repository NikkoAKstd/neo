// The panel: draws what the extension posts, posts back what the person does.
(function () {
  "use strict";

  const vscode = acquireVsCodeApi();
  const $ = (id) => document.getElementById(id);
  const feed = $("feed"), text = $("text"), go = $("go"), slash = $("slash"), pieces = $("pieces"), usage = $("usage");
  const post = (type, more) => vscode.postMessage({ type, ...more });

  let state = { modes: null, configOptions: [], commands: [], image: false, pieces: [] };
  let busy = false;
  let images = [];
  let calls = new Map(); // tool call id -> its card
  let outputs = new Map(); // terminal id -> its <pre>
  let early = new Map(); // output that came before the card knew its terminal
  let stream; // the text being written: { kind, node, raw, due }
  let plan;

  function el(tag, cls, content) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (content !== undefined) e.textContent = content;
    return e;
  }

  // Drawn here, in the colour of the text: nothing to load, nothing the policy of the page would refuse.
  const ICONS = {
    check: "M3 8.5 6.5 12 13 4.5",
    cross: "M4 4l8 8M12 4l-8 8",
    chevron: "M6 3.5 10.5 8 6 12.5",
    send: "M8 13V3M3.5 7.5 8 3l4.5 4.5",
    stop: "M4.5 4.5h7v7h-7z",
    todo: "M8 2.5a5.5 5.5 0 1 1 0 11 5.5 5.5 0 0 1 0-11z",
    doing: "M8 2.5a5.5 5.5 0 1 1 0 11 5.5 5.5 0 0 1 0-11zM8 6a2 2 0 1 1 0 4 2 2 0 0 1 0-4z",
    agents: "M2.5 2.5h4v4h-4zM9.5 2.5h4v4h-4zM2.5 9.5h4v4h-4zM9.5 9.5h4v4h-4z",
  };

  function svg(tag, attributes) {
    const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [k, v] of Object.entries(attributes)) e.setAttribute(k, v);
    return e;
  }

  function icon(name) {
    const e = svg("svg", { viewBox: "0 0 16 16", class: `icon i-${name}`, "aria-hidden": "true", focusable: "false" });
    e.append(svg("path", { d: ICONS[name] }));
    return e;
  }

  function button(label, cls, run) {
    const b = el("button", cls, label);
    b.type = "button";
    b.addEventListener("click", run);
    return b;
  }

  /** Adds to the feed; follows it only if the person was at its end. */
  function follow(change) {
    const end = feed.scrollHeight - feed.scrollTop - feed.clientHeight < 40;
    const r = change();
    if (end) feed.scrollTop = feed.scrollHeight;
    return r;
  }

  // -------------------------------------------------------------- the feed

  const STARTS = [
    ["/review", "Review my changes"],
    ["/init", "Write an AGENTS.md for this folder"],
    ["/doctor", "Check the setup"],
  ];

  const matrix = () => (state.configOptions ?? []).find((o) => o.id === "matrix");

  function welcome() {
    const w = el("section", "welcome");
    w.append(el("h2", "", "What should neo do here?"), el("p", "", "It reads this folder, and asks before it edits a file or runs a command."));
    w.append(el("div", "starts"));
    feed.append(w);
    drawStarts();
  }

  /** What an empty conversation offers; Matrix mode only when this neo has it. */
  function drawStarts() {
    const list = feed.querySelector(".welcome .starts");
    if (!list) return;
    const start = (what, how, run) => {
      const b = button("", "start", run);
      b.append(el("span", "what", what), el("span", "how", how));
      return b;
    };
    const all = STARTS.map(([what, how]) => start(what, how, () => { text.value = `${what} `; text.focus(); grow(); }));
    const m = matrix();
    if (m && m.currentValue !== "on")
      all.push(start("Matrix mode", "Spread a large job over many agents", () => { post("option", { id: m.id, value: "on" }); text.focus(); }));
    list.replaceChildren(...all);
  }

  function reset() {
    calls = new Map(); outputs = new Map(); early = new Map();
    stream = undefined; plan = undefined;
    feed.replaceChildren();
    usage.textContent = "";
    welcome();
  }

  function append(node) {
    feed.querySelector(".welcome")?.remove();
    stream = undefined;
    feed.append(node);
    return node;
  }

  function said(kind, part) {
    if (stream?.kind !== kind) {
      let node, body;
      if (kind === "thought") {
        node = el("details", "thought");
        const summary = el("summary");
        summary.append(icon("chevron"), "Thinking");
        node.append(summary, (body = el("div", "raw")));
      } else node = body = el("div", kind);
      append(node);
      stream = { kind, body, raw: "" };
    }
    const s = stream;
    s.raw += part;
    if (kind !== "neo") return void (s.body.textContent = s.raw);
    // A long answer is drawn again as it comes: at most once per frame.
    s.due ??= requestAnimationFrame(() => {
      s.due = undefined;
      follow(() => s.body.replaceChildren(neoMarkdown(document, s.raw)));
    });
  }

  function user(m) {
    const node = append(el("div", "user"));
    if (m.text) node.append(el("div", "raw", m.text));
    for (const url of m.images ?? []) {
      const i = el("img");
      i.src = url;
      i.alt = "Attached image";
      node.append(i);
    }
    if (m.pieces?.length) node.append(el("div", "with", m.pieces.join("  ")));
  }

  function problem(m) {
    const node = append(el("div", "problem"));
    node.setAttribute("role", "alert");
    node.append(el("div", "text"));
    node.firstChild.append(neoMarkdown(document, m.text));
    if (m.action) node.append(button(m.action.title, "", () => post("command", { command: m.action.command })));
  }

  function showPlan(entries) {
    if (!plan?.isConnected) plan = append(el("ul", "plan"));
    const mark = { completed: "check", in_progress: "doing", pending: "todo" };
    plan.replaceChildren(...entries.map((e) => {
      const li = el("li", e.status);
      li.setAttribute("aria-label", `${e.content}, ${e.status.replace("_", " ")}`);
      li.append(icon(mark[e.status] ?? "todo"), el("span", "", e.content));
      return li;
    }));
  }

  // -------------------------------------------------------------- the tools

  /** The lines of a diff around what changes; the diff editor shows the rest. */
  function lines(oldText, newText) {
    const split = (t) => { const l = (t ?? "").split("\n"); if (l.at(-1) === "") l.pop(); return l; };
    const a = split(oldText), b = split(newText);
    let from = 0, endA = a.length, endB = b.length;
    while (from < endA && from < endB && a[from] === b[from]) from++;
    while (endA > from && endB > from && a[endA - 1] === b[endB - 1]) { endA--; endB--; }
    const out = [];
    const put = (sign, l) => out.push([sign, l]);
    for (const l of a.slice(Math.max(from - 2, 0), from)) put(" ", l);
    const x = a.slice(from, endA), y = b.slice(from, endB);
    if (x.length * y.length <= 250000) {
      // The longest common lines, so that two changes far apart do not show all that is between them as changed.
      const best = Array.from({ length: x.length + 1 }, () => new Uint32Array(y.length + 1));
      for (let i = x.length - 1; i >= 0; i--)
        for (let j = y.length - 1; j >= 0; j--)
          best[i][j] = x[i] === y[j] ? best[i + 1][j + 1] + 1 : Math.max(best[i + 1][j], best[i][j + 1]);
      let i = 0, j = 0;
      while (i < x.length || j < y.length) {
        if (i < x.length && j < y.length && x[i] === y[j]) { put(" ", x[i++]); j++; }
        else if (i < x.length && (j >= y.length || best[i + 1][j] >= best[i][j + 1])) put("-", x[i++]);
        else put("+", y[j++]);
      }
    } else {
      for (const l of x) put("-", l);
      for (const l of y) put("+", l);
    }
    for (const l of a.slice(endA, endA + 2)) put(" ", l);
    return out;
  }

  const DIFF_LINES = 60;

  function diff(c) {
    const box = el("div", "diff");
    const all = lines(c.oldText, c.newText);
    const count = (s) => all.filter(([x]) => x === s).length;
    const head = el("div", "head");
    head.append(
      button(c.name || c.path, "link", () => post("file", { path: c.path })),
      el("span", "added", `+${count("+")}`), el("span", "removed", `-${count("-")}`),
      button("Open diff", "quiet", () => post("diff", { key: c.key })),
    );
    const pre = el("pre");
    for (const [sign, l] of all.slice(0, DIFF_LINES))
      pre.append(el("span", sign === "+" ? "added" : sign === "-" ? "removed" : "", `${sign} ${l}\n`));
    if (all.length > DIFF_LINES) pre.append(el("span", "more", `… ${all.length - DIFF_LINES} more lines in the diff`));
    box.append(head, pre);
    return box;
  }

  function content(list) {
    return list.map((c) => {
      if (c.type === "diff") return diff(c);
      if (c.type === "terminal") {
        const pre = outputs.get(c.terminalId) ?? el("pre", "output", early.get(c.terminalId) ?? "");
        early.delete(c.terminalId);
        outputs.set(c.terminalId, pre);
        return pre;
      }
      if (c.content?.type === "text") return el("pre", "output", c.content.text);
      return el("span");
    });
  }

  function output(m) {
    const pre = outputs.get(m.terminal);
    if (!pre) return void early.set(m.terminal, ((early.get(m.terminal) ?? "") + m.text).slice(-100000));
    const end = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 20;
    pre.textContent = (pre.textContent + m.text).slice(-100000);
    if (end) pre.scrollTop = pre.scrollHeight;
  }

  function call(u) {
    let c = calls.get(u.toolCallId);
    if (!c) {
      const node = el("details", "call");
      const summary = el("summary"), body = el("div", "body");
      const status = el("span", "status"), title = el("span", "title");
      summary.append(status, title, icon("chevron"));
      node.append(summary, body);
      c = { node, body, status, title };
      calls.set(u.toolCallId, c);
      append(node);
    }
    if (u.title) c.title.textContent = u.title;
    if (u.status) {
      c.node.dataset.status = u.status;
      const mark = { completed: "check", failed: "cross" }[u.status];
      c.status.replaceChildren(...(mark ? [icon(mark)] : []));
      c.status.setAttribute("aria-label", u.status.replace("_", " "));
    }
    const fan = u._meta?.neo?.fanOut;
    if (fan) {
      c.node.classList.add("fan");
      c.body.replaceChildren(dispersion(fan));
      c.node.open = true;
    } else if (u.content) {
      c.body.replaceChildren(...content(u.content));
      // A change and a running command are to be seen; a file that was read is not.
      if (u.content.some((x) => x.type !== "content")) c.node.open = true;
    }
    c.node.classList.toggle("empty", !c.body.childElementCount);
  }

  // -------------------------------------------------------------- the fan-out

  const STATE = { completed: "done", running: "running", queued: "queued" };
  const CELL = 8, GAP = 2;

  /** One square per agent, as many to a line as the card holds. */
  function squares(agents) {
    const across = 24;
    const lines = Math.max(1, Math.ceil(agents.length / across));
    const width = across * (CELL + GAP) - GAP, height = lines * (CELL + GAP) - GAP;
    const box = svg("svg", { class: "squares", width, height, viewBox: `0 0 ${width} ${height}`, "aria-hidden": "true" });
    agents.forEach((a, i) =>
      box.append(svg("rect", { class: STATE[a] ?? "missed", x: (i % across) * (CELL + GAP), y: Math.floor(i / across) * (CELL + GAP), width: CELL, height: CELL, rx: 2 })),
    );
    return box;
  }

  function spent(seconds, tokens) {
    const time = seconds < 60 ? `${Math.round(seconds)}s` : `${Math.floor(seconds / 60)}m${String(Math.round(seconds % 60)).padStart(2, "0")}s`;
    return tokens >= 1000 ? `${time}, ${Math.round(tokens / 1000)}k tokens` : time;
  }

  function dispersion(fan) {
    const box = el("div", "phases");
    let working = 0;
    for (const p of fan.phases) {
      const of = (s) => p.agents.filter((a) => a === s).length;
      const done = of("completed"), missed = p.agents.length - done - of("running") - of("queued");
      working += of("running");
      const row = el("div", "phase");
      const head = el("div", "head");
      head.append(el("span", "name", p.name), el("span", "count", !p.agents.length ? "to come" : missed ? `${done}/${p.agents.length}, ${missed} failed` : `${done}/${p.agents.length}`));
      row.append(head);
      if (p.agents.length) row.append(squares(p.agents));
      box.append(row);
    }
    const state = { running: `${working} working`, paused: "paused", completed: "finished", stopped: "stopped", failed: "failed" }[fan.status] ?? fan.status;
    box.append(el("div", "foot", `${state}, ${spent(fan.seconds ?? 0, fan.tokens ?? 0)}`));
    return box;
  }

  // -------------------------------------------------------------- the questions

  /** A question with free text, one choice or several. */
  function question(m) {
    const node = append(el("form", "ask"));
    node.id = m.id;
    node.setAttribute("aria-label", "Neo asks");
    node.append(el("p", "raw title", m.question));
    const choices = m.choices ?? [];
    const boxes = choices.map((c) => {
      const label = el("label", "choice");
      const input = el("input");
      input.type = m.multiSelect ? "checkbox" : "radio";
      input.name = `${m.id}-choice`;
      input.value = c;
      label.append(input, el("span", "", c));
      node.append(label);
      return input;
    });
    const free = el("textarea", "free");
    free.rows = 2;
    free.placeholder = choices.length ? "Or write your own answer" : "Your answer";
    free.setAttribute("aria-label", "Your answer");
    node.append(free);
    const answer = () => free.value.trim() || boxes.filter((b) => b.checked).map((b) => b.value).join(", ");
    const row = node.appendChild(el("div", "row"));
    const send = el("button", "", "Answer");
    send.type = "submit";
    send.disabled = true;
    row.append(send, button("Skip", "quiet", () => post("reply", { id: m.id })));
    node.addEventListener("input", () => (send.disabled = !answer()));
    node.addEventListener("submit", (e) => {
      e.preventDefault();
      if (answer()) post("reply", { id: m.id, answer: answer() });
    });
    free.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); node.requestSubmit(); }
    });
  }

  function ask(m) {
    const node = append(el("section", "ask"));
    node.id = m.id;
    node.setAttribute("role", "alertdialog");
    node.setAttribute("aria-label", "Neo asks");
    node.append(el("p", "raw title", m.call.title ?? "May neo go on?"));
    for (const c of m.call.content ?? []) {
      if (c.type === "content" && c.content?.type === "text") {
        const t = node.appendChild(el("div", "text"));
        t.append(neoMarkdown(document, c.content.text));
      } else node.append(...content([c]));
    }
    const row = node.appendChild(el("div", "row"));
    m.options.forEach((o, i) => {
      const cls = o.kind?.startsWith("reject") ? "quiet" : i ? "second" : "";
      row.append(button(o.name, cls, () => post("answer", { id: m.id, option: o.optionId })));
    });
  }

  function update(u) {
    switch (u.sessionUpdate) {
      case "agent_message_chunk": return said("neo", u.content.text ?? "");
      case "agent_thought_chunk": return said("thought", u.content.text ?? "");
      case "user_message_chunk": return said("user", u.content.text ?? "");
      case "tool_call": case "tool_call_update": return call(u);
      case "plan": return showPlan(u.entries);
    }
  }

  // -------------------------------------------------------------- the composer

  function select(label, value, options, change) {
    const s = el("select");
    s.title = label;
    s.setAttribute("aria-label", label);
    for (const [v, name, about] of options) {
      const o = new Option(name, v, false, v === value);
      if (about) o.title = about;
      s.append(o);
    }
    s.addEventListener("change", () => change(s.value));
    return s;
  }

  /** Matrix mode: a switch of its own, not one more list to open. */
  function toggle(o) {
    const on = o.currentValue === "on";
    const b = button("", "toggle", () => post("option", { id: o.id, value: on ? "off" : "on" }));
    b.setAttribute("role", "switch");
    b.setAttribute("aria-checked", String(on));
    b.title = o.description ?? o.name;
    b.append(icon("agents"), el("span", "", o.name.replace(/ mode$/, "")));
    return b;
  }

  function drawState() {
    const all = [];
    const m = state.modes;
    if (m) all.push(select("Mode", m.currentModeId, m.availableModes.map((x) => [x.id, x.name, x.description]), (value) => post("mode", { value })));
    for (const o of state.configOptions ?? []) {
      if (o.type !== "select") continue;
      if (o.id === "matrix") {
        all.push(toggle(o));
        continue;
      }
      all.push(select(o.name, o.currentValue, o.options.map((x) => [x.value, o.id === "effort" ? `effort ${x.name}` : x.name, x.description]), (value) => post("option", { id: o.id, value })));
    }
    const held = document.activeElement?.closest?.("#choices") && document.activeElement.getAttribute("role");
    // How full the context is flows with the settings: a column of its own would crowd a narrow side bar.
    $("choices").replaceChildren(...all, usage);
    if (held === "switch") $("choices").querySelector("[role=switch]")?.focus();
    drawStarts();
    drawPieces();
  }

  function drawPieces() {
    const chip = (label, drop, url) => {
      const c = el("span", "chip");
      if (url) { const i = el("img"); i.src = url; i.alt = ""; c.append(i); }
      const x = button("×", "quiet", drop);
      x.setAttribute("aria-label", `Remove ${label}`);
      c.append(el("span", "", label), x);
      return c;
    };
    pieces.replaceChildren(
      ...(state.pieces ?? []).map((p, index) => chip(p, () => post("drop", { index }))),
      ...images.map((i) => chip(i.name, () => { images = images.filter((x) => x !== i); drawPieces(); }, i.url)),
    );
  }

  function drawBusy() {
    document.body.classList.toggle("busy", busy);
    const label = busy ? "Stop" : "Send";
    go.replaceChildren(icon(busy ? "stop" : "send"), el("span", "sr", label));
    go.title = busy ? "Stop (Esc)" : "Send (Enter)";
    $("working").hidden = !busy;
  }

  function grow() {
    text.style.height = "auto";
    text.style.height = `${Math.min(text.scrollHeight, 240)}px`;
  }

  function send() {
    if (busy) return;
    const t = text.value;
    if (!t.trim() && !images.length && !state.pieces?.length) return;
    post("send", { text: t, images });
    text.value = "";
    images = [];
    drawPieces(); grow(); closeSlash();
    feed.scrollTop = feed.scrollHeight;
  }

  let found = [], at = 0;
  function closeSlash() { slash.hidden = true; found = []; }
  function openSlash() {
    const m = /^\/([\w:-]*)$/.exec(text.value);
    found = m ? (state.commands ?? []).filter((c) => c.name.startsWith(m[1])).slice(0, 40) : [];
    if (!found.length) return closeSlash();
    at = 0;
    slash.hidden = false;
    drawSlash();
  }
  function drawSlash() {
    slash.replaceChildren(...found.map((c, i) => {
      const o = el("div", "option");
      o.setAttribute("role", "option");
      o.setAttribute("aria-selected", String(i === at));
      o.append(el("b", "", `/${c.name}`), ` ${c.input?.hint ?? ""}`, el("span", "about", c.description));
      o.addEventListener("mousedown", (e) => { e.preventDefault(); at = i; pickSlash(); });
      return o;
    }));
    slash.children[at]?.scrollIntoView({ block: "nearest" });
  }
  function pickSlash() {
    text.value = `/${found[at].name} `;
    closeSlash(); grow(); text.focus();
  }

  text.addEventListener("input", () => { grow(); openSlash(); });
  text.addEventListener("blur", closeSlash);
  text.addEventListener("keydown", (e) => {
    if (e.isComposing) return;
    if (found.length) {
      const go = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (go) { e.preventDefault(); at = (at + go + found.length) % found.length; return drawSlash(); }
      const whole = found[at].name === text.value.slice(1);
      if (e.key === "Tab" || (e.key === "Enter" && !whole)) { e.preventDefault(); return pickSlash(); }
      if (e.key === "Escape") { e.preventDefault(); return closeSlash(); }
    }
    if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(); }
    else if (e.key === "Escape" && busy) post("stop");
  });
  $("composer").addEventListener("submit", (e) => { e.preventDefault(); busy ? post("stop") : send(); });

  function take(files) {
    for (const f of files) {
      if (!/^image\/(png|jpeg|webp|gif)$/.test(f.type)) continue;
      if (!state.image) { append(el("div", "note", "This model does not see images: name one that does in routing.vision.")); continue; }
      const r = new FileReader();
      r.onload = () => { images.push({ name: f.name || "image", url: r.result }); drawPieces(); };
      r.readAsDataURL(f);
    }
  }
  text.addEventListener("paste", (e) => {
    const files = [...(e.clipboardData?.files ?? [])];
    if (files.length) { e.preventDefault(); take(files); }
  });
  document.addEventListener("dragover", (e) => e.preventDefault());
  document.addEventListener("drop", (e) => { e.preventDefault(); take(e.dataTransfer?.files ?? []); });

  document.addEventListener("click", (e) => {
    const a = e.target.closest?.("a");
    if (!a) return;
    e.preventDefault();
    if (a.dataset.href) post("link", { href: a.dataset.href });
    else if (a.dataset.path) {
      const m = /^(.*?)(?:[:#]L?(\d+).*)?$/.exec(a.dataset.path);
      post("file", { path: decodeURI(m[1]), line: m[2] ? Number(m[2]) : undefined });
    }
  });

  window.addEventListener("message", ({ data: m }) => {
    switch (m.type) {
      case "reset": return reset();
      case "state": state = { ...state, ...m }; return drawState();
      case "busy": busy = m.on; return drawBusy();
      case "focus": return text.focus();
      case "usage": {
        const n = m.size ? `${Math.round((m.used / m.size) * 100)}%` : "";
        usage.textContent = n;
        usage.title = n && `${n} of the context is used`;
        return;
      }
      case "answered": return document.getElementById(m.id)?.remove();
    }
    follow(() => {
      if (m.type === "user") user(m);
      else if (m.type === "problem") problem(m);
      else if (m.type === "ask") ask(m);
      else if (m.type === "question") question(m);
      else if (m.type === "output") output(m);
      else if (m.type === "update") update(m.update);
      else if (m.type === "end") { stream = undefined; plan = undefined; if (m.note) append(el("div", "note", m.note)); }
    });
  });
  drawBusy();
  post("ready");
})();
