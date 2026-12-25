import { describe, expect, it } from "vitest";
import { layoutPatch, layoutTextFromDoc } from "./layoutsync";
import { freshDefault, parseLayout, moveWidget } from "./widgets";

describe("layoutTextFromDoc", () => {
  it("lit le texte rangé sous webui.today_layout", () => {
    expect(layoutTextFromDoc({ webui: { today_layout: "{}" }, model: "m" })).toBe("{}");
  });
  it("rend null quand rien n'est utilisable", () => {
    for (const doc of [null, undefined, "x", {}, { webui: null }, { webui: {} }, { webui: { today_layout: 3 } }, { webui: { today_layout: "  " } }])
      expect(layoutTextFromDoc(doc)).toBeNull();
  });
});

describe("layoutPatch", () => {
  it("fait l'aller-retour, ordre des widgets compris", () => {
    const l = moveWidget(freshDefault(), "w1", 1);
    const back = parseLayout(layoutTextFromDoc(layoutPatch(l)));
    expect(back.widgets.map((w) => w.id)).toEqual(l.widgets.map((w) => w.id));
    expect(back.widgets[0]!.id).not.toBe("w1");
  });
});
