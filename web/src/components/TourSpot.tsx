"use client";

import { usePathname } from "next/navigation";
import { useEffect } from "react";
import { tourName } from "@/lib/whatsnew";

/** « Montre-moi » : si l'adresse porte `?tour=nom`, fait défiler jusqu'à l'élément `data-tour="nom"` et le fait clignoter. */
export function TourSpot() {
  const path = usePathname();
  useEffect(() => {
    const name = tourName(new URLSearchParams(window.location.search).get("tour"));
    if (!name) return;
    let tries = 0;
    const t = setInterval(() => {
      const el = document.querySelector<HTMLElement>(`[data-tour="${name}"]`);
      if (!el && ++tries < 20) return; // la page charge encore : 20 essais de 250 ms
      clearInterval(t);
      if (!el) return;
      el.scrollIntoView({ block: "center", behavior: "smooth" });
      el.classList.add("tour-spot");
      setTimeout(() => el.classList.remove("tour-spot"), 4000);
    }, 250);
    return () => clearInterval(t);
  }, [path]);
  return null;
}
