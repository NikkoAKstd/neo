import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Info } from "./Info";

const html = (props: { about?: string; text?: string }, children: string) => renderToStaticMarkup(createElement(Info, { ...props, children }));

describe("Info", () => {
  it("ne montre pas l'explication d'office, et nomme son bouton", () => {
    const out = html({ about: "Fournisseurs" }, "Une longue explication.");
    expect(out).not.toContain("Une longue explication.");
    expect(out).toContain('aria-label="En savoir plus\u00a0: Fournisseurs"');
    expect(out).toContain('aria-expanded="false"');
  });

  it("avec un texte, le bouton se lit tel quel", () => {
    const out = html({ about: "Mode Code", text: "Comment ça marche ?" }, "Une copie neuve.");
    expect(out).toContain("Comment ça marche ?");
    expect(out).not.toContain("Une copie neuve.");
  });
});
