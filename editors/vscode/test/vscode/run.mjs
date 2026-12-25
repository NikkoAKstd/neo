// The extension in a real VS Code, with a real `neo` and a scripted model on this machine.
//
//   VSCODE=/path/to/code NEO_BIN=/path/to/neo node test/vscode/run.mjs [screenshot folder]
//
// With a folder, it also takes docs/assets/editors/vscode.png (screen of 2560x1600: `xvfb-run -s "-screen 0 2560x1600x24"`).
// Needs Playwright (`npm i --no-save playwright`, or an installation of the machine) and a display (`xvfb-run`).

import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const { _electron } = createRequire(import.meta.url)("playwright");
const root = fileURLToPath(new URL("../..", import.meta.url));
const code = process.env.VSCODE ?? "code";
const neo = process.env.NEO_BIN ?? path.join(root, "../../target/debug/neo");
const shots = process.argv[2];

const call = (name, args) => ({ name, args });
const script = [
  [call("read_file", { path: "src/greet.ts" })],
  [call("patch_file", { path: "src/greet.ts", old_string: "return 'Hello ' + name;", new_string: "return `Hello ${name.trim()}`;" })],
  [call("shell_exec", { command: "echo 1 test passed" })],
  "`greet` now trims the name:\n\n- the change is in [src/greet.ts](src/greet.ts)\n- the test **passes**",
  "It greets a person by name.",
];
const asked = [];
const model = http.createServer((q, r) => {
  let body = "";
  q.on("data", (d) => (body += d));
  q.on("end", () => {
    if (!q.url.endsWith("/chat/completions")) return r.writeHead(404).end();
    const request = JSON.parse(body);
    // The title of the conversation is asked without tools.
    const step = request.tools?.length ? (asked.push(request), script.shift() ?? "Done.") : "Trim the name";
    const text = typeof step === "string";
    const delta = text
      ? { content: step }
      : { tool_calls: step.map((c, index) => ({ index, id: `call-${script.length}`, type: "function", function: { name: c.name, arguments: JSON.stringify(c.args) } })) };
    r.writeHead(200, { "content-type": "text/event-stream" });
    r.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta }] })}\n\n`);
    r.end(`data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: text ? "stop" : "tool_calls" }], usage: { prompt_tokens: 9000, completion_tokens: 40, total_tokens: 9040 } })}\n\ndata: [DONE]\n\n`);
  });
});
await new Promise((ok) => model.listen(0, "127.0.0.1", ok));

const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "nv-")));
const [home, project, user] = ["home", "greeter", "user"].map((d) => path.join(tmp, d));
fs.mkdirSync(path.join(project, "src"), { recursive: true });
fs.mkdirSync(path.join(user, "User"), { recursive: true });
fs.mkdirSync(home);
const file = path.join(project, "src/greet.ts");
fs.writeFileSync(file, "/** Greets a person. */\nexport function greet(name: string): string {\n  return 'Hello ' + name;\n}\n");
fs.writeFileSync(path.join(home, "config.yaml"), `llm:\n  base_url: http://127.0.0.1:${model.address().port}/v1\n  model: demo\n`);
fs.writeFileSync(path.join(user, "User/settings.json"), JSON.stringify({
  "neo.command": neo,
  "security.workspace.trust.enabled": false,
  "workbench.startupEditor": "none",
  "telemetry.telemetryLevel": "off",
  "update.mode": "none",
  "extensions.autoCheckUpdates": false,
  "chat.disableAIFeatures": true,
  "workbench.secondarySideBar.defaultVisibility": "hidden",
  "window.titleBarStyle": "custom",
  "window.dialogStyle": "custom",
  "window.title": "${rootName}",
}));

const app = await _electron.launch({
  executablePath: code,
  args: [
    "--no-sandbox", "--disable-gpu", ...(shots ? ["--force-device-scale-factor=2"] : []), "--skip-welcome", "--skip-release-notes", "--disable-workspace-trust",
    `--extensionDevelopmentPath=${root}`, `--user-data-dir=${user}`, `--extensions-dir=${path.join(tmp, "ext")}`,
    project, file,
  ],
  env: { ...process.env, NEO_HOME: home, NO_PROXY: "127.0.0.1,localhost", no_proxy: "127.0.0.1,localhost" },
});

const page = await app.firstWindow();
const shot = async (name) => {
  if (!shots) return;
  // "It is not recommended to run Code as root user."
  await page.addStyleTag({ content: ".notifications-toasts { display: none !important }" }).catch(() => undefined);
  await page.screenshot({ path: path.join(shots, `${name}.png`) });
};
const wait = async (what, check) => {
  for (const end = Date.now() + 30000; Date.now() < end; await new Promise((ok) => setTimeout(ok, 100))) {
    const v = await Promise.resolve().then(check).catch(() => undefined);
    if (v) return v;
  }
  throw new Error(`not seen: ${what}`);
};
const command = async (title) => {
  await page.keyboard.press("F1");
  await page.locator(".quick-input-widget input").first().fill(`>${title}`);
  await page.locator(".quick-input-list .monaco-list-row").first().waitFor();
  await page.keyboard.press("Enter");
};
const step = (t) => console.log(`ok - ${t}`);

try {
  await page.setViewportSize?.({ width: 1280, height: 800 }).catch(() => undefined);
  await page.locator(".monaco-editor").first().waitFor({ timeout: 60000 });
  await command("Neo: Focus the Chat");
  const chat = await wait("the panel", async () => {
    for (const f of page.frames()) if (await f.locator("#composer").count().catch(() => 0)) return f;
  });
  await wait("the settings of the session", () => chat.locator("#choices select").count());
  step("the panel opens and the agent starts");
  assert.deepEqual(await chat.locator("#choices select").first().locator("option").allTextContents(), ["Default", "Accept edits", "Plan"]);

  // The selection goes with the message, and the text that is not saved is what the agent reads.
  await page.locator(".monaco-editor .view-line").nth(2).click();
  await page.keyboard.press("End");
  await page.keyboard.type(" // typed");
  await page.keyboard.press("Home");
  await page.keyboard.press("Shift+End");
  await command("Neo: Send Selection to Neo");
  await wait("the selection", async () => (await chat.locator(".chip").textContent()).includes("src/greet.ts:3"));
  step("the selection is attached");
  const box = chat.locator("#text");
  await box.fill("/re");
  await wait("the commands", async () => (await chat.locator("#slash .option").first().textContent()).includes("/re"));
  step("the commands are completed");
  await box.fill("Trim the name before greeting, then run the test");
  await box.press("Enter");

  await chat.locator(".ask .diff").waitFor({ timeout: 30000 });
  assert.match(await chat.locator(".ask .diff .removed").last().textContent(), /'Hello ' \+ name; \/\/ typed/);
  await wait("the diff editor", () => page.locator(".monaco-diff-editor").count());
  assert.match(fs.readFileSync(file, "utf8"), /return 'Hello ' \+ name;\n/, "nothing is written before the answer");
  await new Promise((ok) => setTimeout(ok, 800));
  await shot("vscode");
  step("a change is shown as a diff before it is made");
  await chat.locator(".ask button", { hasText: /allow|yes|once/i }).first().click();
  await wait("the change", () => fs.readFileSync(file, "utf8").includes("name.trim()"));
  assert.match(fs.readFileSync(file, "utf8"), /\/\/ typed/, "what was typed is kept");
  await wait("the diff to close", async () => !(await page.locator(".monaco-diff-editor").count()));
  step("the change is written through the editor, with what was not saved");

  await chat.locator(".ask .title", { hasText: "echo 1 test passed" }).waitFor();
  await chat.locator(".ask button", { hasText: /allow|yes|once/i }).first().click();
  await wait("the output", async () => (await chat.locator(".call .output").allTextContents()).some((t) => t.includes("1 test passed")));
  await chat.locator(".neo li strong", { hasText: "passes" }).waitFor();
  await wait("the end", async () => (await chat.locator("#go").textContent()) === "Send");
  step("the command runs, its output and the answer are shown");
  await shot("vscode-chat");
  const first = asked[0].messages.map((m) => JSON.stringify(m.content)).join("\n");
  assert.match(first, /greet\.ts/);
  assert.match(first, /typed/);

  await chat.locator("#choices select").first().selectOption("plan");
  await box.fill("What does it do?");
  await box.press("Enter");
  await wait("the answer", async () => (await chat.locator(".neo").last().textContent()).includes("greets a person"));
  step("a second message, in plan mode");

  await command("Neo: New Conversation");
  await chat.locator(".welcome").waitFor();
  await command("Neo: Open a Conversation...");
  const row = page.locator(".quick-input-list .monaco-list-row", { hasText: /trim/i }).first();
  await row.waitFor();
  await page.keyboard.press("Enter");
  await wait("the past", async () => (await chat.locator(".neo").count()) >= 2 && (await chat.locator(".call").count()) >= 3);
  assert.equal(await chat.locator(".problem").count(), 0);
  step("a conversation is found again");
} catch (e) {
  await shot("failure");
  for (const f of page.frames()) {
    const t = await f.locator("#feed").innerText({ timeout: 500 }).catch(() => undefined);
    if (t !== undefined) console.error(`--- panel\n${t}`);
  }
  console.error(e);
  process.exitCode = 1;
} finally {
  await app.close();
  model.close();
  fs.rmSync(tmp, { recursive: true, force: true });
}
