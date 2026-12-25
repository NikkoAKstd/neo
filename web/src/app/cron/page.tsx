import { tr } from "@/lib/i18n";
import { Cron } from "@/components/Cron";

export const metadata = { title: tr("Neo — Tâches planifiées") };

export default function Page() {
  return <Cron />;
}
