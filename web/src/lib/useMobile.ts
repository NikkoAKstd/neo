import { useEffect, useRef, useState } from "react";

/**
 * Vrai quand l'écran est celui d'un téléphone (≤ 760 px, comme les règles CSS). Une référence, pas un état : elle
 * sert à décider quoi présélectionner au chargement, sans refaire l'affichage.
 */
export function useMobileRef() {
  const mobile = useRef(false);
  useEffect(() => {
    const mq = window.matchMedia("(max-width: 760px)");
    mobile.current = mq.matches;
    const on = (e: MediaQueryListEvent) => (mobile.current = e.matches);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, []);
  return mobile;
}

/**
 * Vrai sur un écran tactile (pointeur grossier) : le téléphone a un appareil photo et une photothèque à proposer, le
 * bureau non (l'attribut `capture` d'un champ fichier y est ignoré).
 */
export function useTouch(): boolean {
  const [touch, setTouch] = useState(false);
  useEffect(() => {
    const mq = window.matchMedia("(pointer: coarse)");
    setTouch(mq.matches);
    const on = (e: MediaQueryListEvent) => setTouch(e.matches);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, []);
  return touch;
}
