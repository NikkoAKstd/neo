// Le bureau de l'agent, vu et tenu par la personne (`computer.*`).

export interface ScreenWindow {
  id: number;
  app: string;
  title: string;
  front: boolean;
}

/** Un programme du bureau (`computer.apps`). */
export interface ScreenApp {
  id: string;
  name: string;
  about?: string;
}

export interface ScreenFrame {
  open: boolean;
  tag?: string;
  size?: [number, number];
  pointer?: [number, number];
  windows?: ScreenWindow[];
  /** JPEG en base64, seulement si l'écran a changé depuis `seen`. */
  image?: string;
  /** Qui tient la souris, si ce n'est pas l'agent. */
  holder?: string | null;
  mine?: boolean;
  /** Une démonstration est en cours : combien de gestes la personne a montrés. */
  demo?: number | null;
}

export type ScreenAction =
  | { action: "click"; x: number; y: number; button?: "left" | "middle" | "right"; count?: number }
  | { action: "drag"; x: number; y: number; to_x: number; to_y: number }
  | { action: "scroll"; x: number; y: number; direction: "up" | "down" | "left" | "right"; amount: number }
  | { action: "type"; text: string }
  | { action: "key"; keys: string };

type Box = { left: number; top: number; width: number; height: number };

/** Le point de l'écran du bureau sous le point `(x, y)` de la page. */
export function toScreen(x: number, y: number, box: Box, size: [number, number]): [number, number] {
  const at = (v: number, start: number, length: number, max: number) =>
    Math.min(max - 1, Math.max(0, Math.floor(((v - start) / Math.max(1, length)) * max)));
  return [at(x, box.left, box.width, size[0]), at(y, box.top, box.height, size[1])];
}

const KEYS: Record<string, string> = {
  Enter: "Enter", Tab: "Tab", Escape: "Escape", Backspace: "Backspace", Delete: "Delete", Insert: "Insert", " ": "Space",
  ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
  PageUp: "PageUp", PageDown: "PageDown", Home: "Home", End: "End", "+": "plus", "-": "minus",
};

type KeyLike = { key: string; ctrlKey: boolean; altKey: boolean; shiftKey: boolean; metaKey: boolean; altGraph?: boolean };

/** L'action d'une touche : du texte, une combinaison, ou rien (une touche morte, un modificateur seul). */
export function keyAction(e: KeyLike): ScreenAction | null {
  const one = [...e.key].length === 1;
  // AltGr donne ctrl+alt sous Windows : `@` ou `€` restent du texte.
  const graph = !!e.altGraph && one;
  // ⌘ sur un Mac vaut Ctrl sur le bureau (Linux).
  const ctrl = (e.ctrlKey || e.metaKey) && !graph;
  const alt = e.altKey && !graph;
  if (one && !ctrl && !alt) return { action: "type", text: e.key };
  const name = KEYS[e.key] ?? (/^F([1-9]|1[0-2])$/.test(e.key) || one ? e.key : null);
  if (!name) return null;
  const mods = [ctrl && "ctrl", alt && "alt", e.shiftKey && "shift"].filter(Boolean);
  return { action: "key", keys: [...mods, one ? name.toLowerCase() : name].join("+") };
}

/**
 * Ajoute `next` à la file : ce qui s'écrit ou défile à la suite part en une fois, comme deux clics au même endroit
 * (envoyés l'un après l'autre par une connexion lente, ils ne feraient plus un double clic).
 */
export function enqueue(queue: ScreenAction[], next: ScreenAction): ScreenAction[] {
  const last = queue[queue.length - 1];
  const rest = queue.slice(0, -1);
  if (last?.action === "type" && next.action === "type" && last.text.length + next.text.length <= 2000)
    return [...rest, { action: "type", text: last.text + next.text }];
  if (last?.action === "scroll" && next.action === "scroll" && last.direction === next.direction)
    return [...rest, { ...next, amount: Math.min(30, last.amount + next.amount) }];
  if (last?.action === "click" && next.action === "click" && last.button === next.button && Math.hypot(last.x - next.x, last.y - next.y) < 6) {
    const count = (last.count ?? 1) + (next.count ?? 1);
    if (count <= 3) return [...rest, { ...last, count }];
  }
  return [...queue, next];
}

/** L'appel vise l'ordinateur que la personne prête : elle a cet écran sous les yeux, le volet n'a rien à montrer. */
export function onTheirComputer(args: unknown): boolean {
  return typeof args === "object" && args !== null && (args as { on?: unknown }).on === "person";
}
