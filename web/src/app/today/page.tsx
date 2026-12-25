import { tr } from "@/lib/i18n";
import { Today } from "@/components/Today";

export const metadata = { title: tr("Neo — Dashboard") };

export default function Page() {
  return <Today />;
}
