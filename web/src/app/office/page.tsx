import { tr } from "@/lib/i18n";
import { Office } from "@/components/Office";

export const metadata = { title: tr("Neo — Le bureau") };

export default function Page() {
  return <Office />;
}
