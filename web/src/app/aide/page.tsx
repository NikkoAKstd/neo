import { tr } from "@/lib/i18n";
import { Aide } from "@/components/Aide";

export const metadata = { title: tr("Neo — Aide") };

export default function Page() {
  return <Aide />;
}
