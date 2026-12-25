import { tr } from "@/lib/i18n";
import { OfflinePage } from "@/components/OfflinePage";

export const metadata = { title: tr("Neo — Hors connexion") };

export default function Page() {
  return <OfflinePage />;
}
