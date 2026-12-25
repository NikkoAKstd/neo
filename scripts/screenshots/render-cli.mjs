// Rend une capture de la CLI : le binaire `neo` tourne dans un vrai pseudo-terminal (pty_run.py), sa sortie brute
// (couleurs, curseur, invite) est rejouée dans xterm.js sous Chromium, puis photographiée. On voit donc exactement
// ce que verrait un terminal, sans machine d'état à maintenir ici.

import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);

function run(cmd, args, opts) {
  return new Promise((resolve, reject) => {
    const p = spawn(cmd, args, { stdio: ["ignore", "inherit", "inherit"], ...opts });
    p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`${cmd} ${args[0]} : code ${c}`))));
  });
}

/** Thème sombre repris de DESIGN.md (noir teinté de vert, accent phosphore). */
const THEME = {
  background: "#0c110e", foreground: "#e4eae6", cursor: "#3ddc84", cursorAccent: "#0c110e", selectionBackground: "#26312b",
  black: "#26241f", red: "#e5766b", green: "#8fbf7a", yellow: "#e8b84a", blue: "#7aa7d9", magenta: "#c490d1", cyan: "#6fc1c0", white: "#d8d4ca",
  brightBlack: "#6b675d", brightRed: "#f08f84", brightGreen: "#a6d391", brightYellow: "#f5cd6a", brightBlue: "#94bbe6", brightMagenta: "#d7a8e2", brightCyan: "#8cd4d3", brightWhite: "#f6f4ee",
};

export async function renderTerminal({ shot, stack, env, server, bin, out, root, here, scale }) {
  const tmp = await mkdtemp(path.join(os.tmpdir(), "neo-cli-shot-"));
  try {
    const raw = path.join(tmp, "out.raw");
    const steps = path.join(tmp, "steps.json");
    await writeFile(steps, JSON.stringify(shot.steps ?? []));
    const cmd = shot.cmd.map((c) => ({ "{bin}": bin, "{server}": server })[c] ?? c.replace("{home}", stack.home));
    await run("python3", [path.join(here, "pty_run.py"), "--out", raw, "--cols", String(shot.cols), "--rows", String(shot.rows), "--steps", steps, ...(shot.open ? ["--eof=", "--grace", "0.1"] : shot.grace ? ["--grace", String(shot.grace)] : []), "--", ...cmd], {
      env: { ...stack.env, TERM: "xterm-256color", COLORTERM: "truecolor", LANG: "C.UTF-8", NO_COLOR: undefined, NEO_ASCII: undefined, ...env },
      cwd: path.join(stack.home, "projets", "neo-demo"),
    });
    const bytes = await readFile(raw);

    const { chromium } = await import("playwright");
    const browser = await chromium.launch({ args: ["--no-sandbox"], executablePath: process.env.CHROMIUM_PATH || undefined });
    const page = await (await browser.newContext({ deviceScaleFactor: scale, viewport: { width: 1400, height: 1000 } })).newPage();
    const xtermJs = await readFile(require.resolve("@xterm/xterm/lib/xterm.js"), "utf8");
    const xtermCss = await readFile(require.resolve("@xterm/xterm/css/xterm.css"), "utf8");
    // Le moteur WebGL dessine lui-même les blocs (`▀▄█`, cadres) à pleine hauteur de cellule : avec le
    // moteur DOM, les demi-blocs de l'enseigne laissent des trous dès que l'interligne dépasse 1.
    const webglJs = await readFile(require.resolve("@xterm/addon-webgl/lib/addon-webgl.js"), "utf8");
    const fonts = path.join(root, "web/public/fonts");
    // Polices en data: URL : une page `setContent` (about:blank) ne peut pas lire de fichier local.
    const font = async (f) => `data:font/woff2;base64,${(await readFile(path.join(fonts, f))).toString("base64")}`;
    const latin = await font("jetbrains-mono-latin.woff2");
    const latinExt = await font("jetbrains-mono-latin-ext.woff2");
    await page.setContent(`<!doctype html><meta charset="utf-8"><style>
      ${xtermCss}
      @font-face { font-family: "JetBrains Mono"; src: url("${latin}"); unicode-range: U+0000-00FF, U+0131, U+0152-0153, U+02BB-02BC, U+02C6, U+02DA, U+02DC, U+2000-206F, U+20AC, U+2122, U+2191, U+2193, U+2212, U+2215, U+FEFF, U+FFFD; }
      @font-face { font-family: "JetBrains Mono"; src: url("${latinExt}"); unicode-range: U+0100-02BA, U+02BD-02C5, U+02C7-02CC, U+02CE-02D7, U+02DD-02FF, U+0304, U+0308, U+0329, U+1D00-1DBF, U+1E00-1E9F, U+1EF2-1EFF, U+2020, U+20A0-20AB, U+20AD-20C0, U+2113, U+2C60-2C7F, U+A720-A7FF; }
      html, body { margin: 0; background: #050706; }
      #frame { display: inline-block; margin: 24px; padding: 18px 20px; background: ${THEME.background}; border: 1px solid #26312b; border-radius: 12px; }
    </style><div id="frame"><div id="t"></div></div>`);
    await page.addScriptTag({ content: xtermJs });
    await page.addScriptTag({ content: webglJs });
    await page.evaluate(() => document.fonts.load('15px "JetBrains Mono"'));
    const size = await page.evaluate(async ({ b64, cols, rows, theme }) => {
      const term = new Terminal({ cols, rows, fontFamily: '"JetBrains Mono", monospace', fontSize: 15, lineHeight: 1, theme, cursorBlink: false, allowProposedApi: true, scrollback: 0, cursorStyle: "block", cursorInactiveStyle: "none" });
      term.open(document.getElementById("t"));
      try {
        term.loadAddon(new WebglAddon.WebglAddon());
      } catch {
        // Sans WebGL : le moteur DOM reste, l'enseigne aura des joints.
      }
      const data = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      await new Promise((r) => term.write(data, r));
      // Garde seulement les lignes utilisées (la fenêtre du pty est plus haute que la sortie).
      const buf = term.buffer.active;
      let last = 0;
      for (let y = 0; y < term.rows; y++) if ((buf.getLine(y)?.translateToString(true) ?? "").trim() !== "") last = y;
      // Jamais au-dessus du curseur : xterm retirerait alors des lignes en haut.
      term.resize(cols, Math.min(rows, Math.max(last + 2, buf.cursorY + 1, 3)));
      term.options.cursorInactiveStyle = "none";
      return { rows: term.rows };
    }, { b64: bytes.toString("base64"), cols: shot.cols, rows: shot.rows, theme: THEME });
    // Le moteur WebGL peint après coup ; machine chargée, 300 ms donnaient parfois une image vide.
    await page.waitForTimeout(1200);
    await page.locator("#frame").screenshot({ path: out });
    await browser.close();
    return size;
  } finally {
    await rm(tmp, { recursive: true, force: true });
  }
}
