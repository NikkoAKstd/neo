"use client";

import { useEffect, useState } from "react";
import { tr } from "@/lib/i18n";
import { maintenance, type Maintenance } from "@/lib/maintenance";

/** Le redémarrage qui attend, et le message de l'administrateur : pour tout le monde. */
export function MaintenanceBanner() {
  const [m, setM] = useState<Maintenance | null>(null);
  useEffect(() => {
    let live = true;
    const look = () =>
      void maintenance().then(
        (v) => live && setM(v),
        () => {},
      );
    look();
    const t = setInterval(look, 15_000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, []);
  return (
    <>
      {m?.draining && (
        <div className="banner" role="status">
          {tr("neo va redémarrer dès que les réponses en cours sont finies. Ce que vous écrivez maintenant sera traité après.")}
        </div>
      )}
      {m?.message && (
        <div className="banner" role="status" data-content>
          {m.message.text}
        </div>
      )}
    </>
  );
}
