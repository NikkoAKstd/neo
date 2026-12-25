import { tr } from "@/lib/i18n";
import { Terminal } from "@/components/Terminal";

export const metadata = { title: tr("Neo — CLI") };

export default function Page() {
  return (
    <>
      <h1 className="sr-only">{tr("Terminal Neo")}</h1>
      <Terminal />
    </>
  );
}
