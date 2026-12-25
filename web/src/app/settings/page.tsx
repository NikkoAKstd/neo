import { tr } from "@/lib/i18n";
import { Settings } from "@/components/Settings";

export const metadata = { title: tr("Neo — Réglages") };

export default function Page() {
  return <Settings />;
}
