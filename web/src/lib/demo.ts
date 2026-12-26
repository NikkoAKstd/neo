import { tr, trn } from "@/lib/i18n";
// « Regarde-moi faire » : la personne montre une tâche sur le bureau isolé (`computer.demo`), relit ses gestes, et
// l'agent en fait un skill. Pur, testé dans demo.test.ts.

export interface DemoStep {
  act: { action: string; button?: string; count?: number; direction?: string; text?: string; keys?: string; app?: string };
  /** Le même geste, plusieurs fois de suite. */
  times: number;
  app: string;
  title: string;
  /** Le texte ressemble à un mot de passe. */
  secret: boolean;
  /** JPEG en base64 : l'écran autour du clic. */
  image?: string | null;
}
export interface DemoList {
  steps: DemoStep[];
  /** Les gestes de trop, non retenus. */
  left_out: number;
}
/** Ce que la personne décide d'une étape. */
export type Choice = { keep: boolean; hide: boolean; /** Son image part avec elle ; sans choix, voir `withImage`. */ image?: boolean };

/** Tout est gardé ; ce qui ressemble à un mot de passe est caché. */
export const firstChoices = (steps: DemoStep[]): Choice[] => steps.map((s) => ({ keep: true, hide: s.secret }));

/** Un texte caché ou retiré peut encore se lire à l'écran : les images d'après ne partent que si la personne le veut. */
export const withImage = (steps: DemoStep[], choices: Choice[], n: number): boolean =>
  choices[n]?.image ?? !steps.slice(0, n).some((s, i) => s.act.action === "type" && (choices[i]!.hide || !choices[i]!.keep));

/** Les étapes gardées, telles que le serveur les attend. */
export const keptSteps = (steps: DemoStep[], choices: Choice[]): { n: number; hide: boolean; image: boolean }[] =>
  choices.flatMap((c, n) => (c.keep ? [{ n, hide: c.hide, image: withImage(steps, choices, n) }] : []));

const WAYS: Record<string, () => string> = {
  up: () => tr("Défiler vers le haut"),
  down: () => tr("Défiler vers le bas"),
  left: () => tr("Défiler vers la gauche"),
  right: () => tr("Défiler vers la droite"),
};

/** Le geste, en quelques mots. */
export function stepText({ act, times }: DemoStep, hide = false): string {
  const many = (t: string) => (times > 1 ? `${t} × ${times}` : t);
  switch (act.action) {
    case "open":
      return tr("Ouvrir {0}", act.app ?? "");
    case "click":
      if (act.button === "right") return tr("Clic droit");
      if (act.button === "middle") return tr("Clic du milieu");
      return act.count === 2 ? tr("Double-clic") : act.count === 3 ? tr("Triple clic") : tr("Clic");
    case "drag":
      return tr("Glisser");
    case "scroll":
      return many((WAYS[act.direction ?? ""] ?? WAYS.down!)());
    case "type":
      return hide ? tr("Écrire un texte caché") : tr("Écrire « {0} »", act.text ?? "");
    case "key":
      return many(tr("Touche {0}", act.keys ?? ""));
    default:
      return act.action;
  }
}

const BLOCK = /^([\s\S]*?)\n\n(\[DEMONSTRATION: (\d+) steps[\s\S]*)$/;

/** Un message qui porte une démonstration : ce que la personne a écrit, et le reste à replier. */
export function splitDemo(body: string): { body: string; demo?: { label: string; text: string } } {
  const m = BLOCK.exec(body);
  if (!m) return { body };
  const n = Number(m[3]);
  return { body: m[1]!, demo: { label: trn(n, "Démonstration : {0} étape", "Démonstration : {0} étapes"), text: m[2]! } };
}
