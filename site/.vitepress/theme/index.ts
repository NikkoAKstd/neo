import type { Theme } from "vitepress";
import DefaultTheme from "vitepress/theme-without-fonts";

import Landing from "./Landing.vue";
import Mermaid from "./Mermaid.vue";
import "./style.css";

export default {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component("landing", Landing);
    app.component("Mermaid", Mermaid);
  },
} satisfies Theme;
