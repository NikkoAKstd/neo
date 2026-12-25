<script setup lang="ts">
// La carte d'approbation, à essayer : l'agent propose une commande, le visiteur décide. Rien ne tourne vraiment.
import { nextTick, ref } from "vue";

import type { Demo } from "./copy";

defineProps<{ t: Demo }>();
const answer = ref<"" | "yes" | "no">("");
const again = ref<HTMLButtonElement>();
const first = ref<HTMLButtonElement>();

async function decide(v: "yes" | "no") {
  answer.value = v;
  await nextTick();
  again.value?.focus({ preventScroll: true });
}
async function restart() {
  answer.value = "";
  await nextTick();
  first.value?.focus({ preventScroll: true });
}
</script>

<template>
  <figure class="demo" :aria-label="t.label">
    <p class="you">{{ t.ask }}</p>
    <p>{{ t.found }}</p>
    <div class="card" :class="answer">
      <p class="what">{{ answer === "yes" ? t.ran : answer === "no" ? t.refused : t.what }}</p>
      <pre><code>{{ t.command }}<template v-if="answer === 'yes'">
<span class="out">{{ t.output }}</span></template></code></pre>
      <div v-if="!answer" class="choices">
        <button ref="first" class="btn primary" type="button" @click="decide('yes')">{{ t.allow }}</button>
        <button class="btn" type="button" @click="decide('no')">{{ t.refuse }}</button>
      </div>
    </div>
    <div aria-live="polite">
      <p v-if="answer">{{ answer === "yes" ? t.done : t.kept }}</p>
    </div>
    <figcaption>
      <button v-if="answer" ref="again" type="button" class="again" @click="restart">{{ t.again }}</button>
      <template v-else>{{ t.note }}</template>
    </figcaption>
  </figure>
</template>
