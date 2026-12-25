<script setup lang="ts">
// Les écrans de neo : un choix à gauche, la capture à droite. Au téléphone, la liste défile au-dessus de l'image.
import { ref } from "vue";

import type { Stop } from "./copy";

const props = defineProps<{ items: Stop[]; to: (path: string) => string; more: string }>();
const at = ref(0);

function move(e: KeyboardEvent) {
  const step = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
  if (!step) return;
  e.preventDefault();
  at.value = (at.value + step + props.items.length) % props.items.length;
  (e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>("[role=tab]")[at.value].focus();
}
</script>

<template>
  <div class="stops">
    <div role="tablist" @keydown="move">
      <button v-for="(s, i) in items" :id="`tab-${i}`" :key="s.name" role="tab" type="button" :aria-selected="i === at" :tabindex="i === at ? 0 : -1" aria-controls="screen" @click="at = i">{{ s.name }}</button>
    </div>
    <div id="screen" role="tabpanel" :aria-labelledby="`tab-${at}`">
      <p>{{ items[at].text }} <a :href="to(items[at].page)">{{ more }}</a></p>
      <img :key="at" :src="items[at].image" :alt="items[at].alt" loading="lazy" width="1280" height="800" />
    </div>
  </div>
</template>
