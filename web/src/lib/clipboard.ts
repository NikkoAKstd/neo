// Copier un texte. `navigator.clipboard` n'existe qu'en HTTPS ou sur localhost : sur http://<adresse du réseau local>,
// on passe par une zone de texte cachée, comme avant lui. Rend `false` si le navigateur refuse.

export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* refusé (page sans focus, permission) : on tente l'autre voie */
  }
  const back = document.activeElement as HTMLElement | null;
  const el = document.createElement("textarea");
  el.value = text;
  el.setAttribute("readonly", "");
  el.style.cssText = "position:fixed;top:0;left:0;opacity:0";
  document.body.appendChild(el);
  el.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  el.remove();
  back?.focus?.({ preventScroll: true });
  return ok;
}
