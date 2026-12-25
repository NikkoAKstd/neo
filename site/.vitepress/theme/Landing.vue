<script setup lang="ts">
// L'accueil : le mot dessiné par la pluie, la promesse, puis la carte d'approbation à essayer. En bas, toutes les pages.
import { useData, withBase } from "vitepress";
import { computed } from "vue";

import Approval from "./Approval.vue";
import { copy } from "./copy";
import Rain from "./Rain.vue";
import Tour from "./Tour.vue";

type Group = { text: string; items: { text: string; link: string }[] };
const { lang, theme } = useData();
const t = computed(() => copy[lang.value === "fr" ? "fr" : "en"]);
/** Le plan du site : le même menu que sur les autres pages (nav.mjs). */
const groups = computed(() => Object.values(theme.value.sidebar as Record<string, Group[]>)[0]);
const to = (path: string) => withBase(`${lang.value === "fr" ? "/fr/" : "/"}${path}`);
</script>

<template>
  <div class="landing">
    <Rain />

    <section class="hero wrap">
      <div>
        <h1>{{ t.title }}</h1>
        <p class="lede">{{ t.lede }}</p>
        <div class="actions">
          <a class="btn primary" :href="to('installation/')">{{ t.install }}</a>
          <a class="btn" href="https://github.com/NikkoAKstd/neo">{{ t.source }}</a>
        </div>
        <p class="terms">{{ t.terms }}</p>
      </div>
      <Approval :t="t.demo" />
    </section>

    <section class="tour wrap">
      <h2>{{ t.tourTitle }}</h2>
      <Tour :items="t.tour" :to="to" :more="t.more" />
    </section>

    <section class="privacy">
      <div class="wrap">
        <h2>{{ t.privacyTitle }}</h2>
        <dl>
          <div v-for="row in t.privacy" :key="row[0]">
            <dt>{{ row[0] }}</dt>
            <dd>{{ row[1] }}</dd>
          </div>
        </dl>
      </div>
    </section>

    <section class="wrap where">
      <h2>{{ t.whereTitle }}</h2>
      <ul>
        <li v-for="m in t.where" :key="m[0]">
          <a :href="to(m[0])">{{ m[1] }}</a>
          <span>{{ m[2] }}</span>
        </li>
      </ul>
      <p class="hint">{{ t.whereHint }}</p>
    </section>

    <section class="wrap map">
      <h2>{{ t.mapTitle }}</h2>
      <nav :aria-label="t.mapTitle">
        <div v-for="g in groups" :key="g.text">
          <h3>{{ g.text }}</h3>
          <ul>
            <li v-for="p in g.items" :key="p.link">
              <a :href="withBase(p.link)">{{ p.text }}</a>
            </li>
          </ul>
        </div>
      </nav>
    </section>

    <footer class="wrap">
      <a href="https://github.com/NikkoAKstd/neo/blob/main/LICENSE">{{ t.license }}</a>
      <a :href="`https://github.com/NikkoAKstd/neo/blob/main/${lang === 'fr' ? 'DISCLAIMER.fr.md' : 'DISCLAIMER.md'}`">{{ t.disclaimer }}</a>
      <a :href="`https://github.com/NikkoAKstd/neo/blob/main/${lang === 'fr' ? 'SECURITY.fr.md' : 'SECURITY.md'}`">{{ t.security }}</a>
    </footer>
  </div>
</template>
