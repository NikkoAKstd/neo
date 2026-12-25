import { tr } from "@/lib/i18n";
import { SharedPage } from "@/components/SharedPage";

export const metadata = { title: tr("Neo — Conversation partagée"), referrer: "no-referrer" as const };

export default function Page() {
  return <SharedPage />;
}
