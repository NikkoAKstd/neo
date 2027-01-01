// A Markdown document printed as it looks, so that the browser saves it as PDF: no model, no service, and the
// fonts of the computer. Only the document goes on the paper (globals.css, `body.printing-document`).
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { Markdown } from "@/components/Markdown";

const BODY = "printing-document";

export function printDocument(name: string, text: string): void {
  const holder = document.createElement("div");
  holder.className = "print-document";
  document.body.appendChild(holder);
  const root = createRoot(holder);
  flushSync(() => root.render(<Markdown text={text} />));
  // The browser proposes the title of the page as the name of the file.
  const title = document.title;
  document.title = name;
  document.body.classList.add(BODY);
  const done = () => {
    window.removeEventListener("afterprint", done);
    document.body.classList.remove(BODY);
    document.title = title;
    root.unmount();
    holder.remove();
  };
  window.addEventListener("afterprint", done);
  window.print();
}
