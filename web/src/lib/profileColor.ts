// Une couleur par profil, pour ne pas confondre deux bots d'un coup d'œil. Six teintes qui évitent l'or de la marque ;
// le profil par défaut reste neutre. Déterministe : un même nom a toujours la même couleur. Pures, testées dans
// profileColor.test.ts.

export const PROFILE_HUES = [20, 150, 200, 255, 305, 350] as const;

export function profileHue(name: string): number {
  let h = 2166136261;
  for (let i = 0; i < name.length; i++) h = Math.imul(h ^ name.charCodeAt(i), 16777619);
  return PROFILE_HUES[Math.abs(h) % PROFILE_HUES.length]!;
}

export function profileColor(name: string | undefined): string {
  if (!name || name === "default") return "var(--muted)";
  return `oklch(0.74 0.12 ${profileHue(name)})`;
}
