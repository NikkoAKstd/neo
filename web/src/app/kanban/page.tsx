import { tr } from "@/lib/i18n";
import { Kanban } from "@/components/Kanban";

export const metadata = { title: tr("Neo — Tâches") };

export default function Page() {
  return <Kanban />;
}
