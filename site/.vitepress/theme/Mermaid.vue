<script setup lang="ts">
// Un schéma ```mermaid, dessiné dans le navigateur. La bibliothèque n'est chargée que sur les pages qui en ont un.
import { useData } from "vitepress";
import { onMounted, ref, watch } from "vue";

const props = defineProps<{ code: string }>();
const { isDark } = useData();
const svg = ref("");
const source = decodeURIComponent(props.code);
let n = 0;

async function draw() {
  const { default: mermaid } = await import("mermaid");
  mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme: isDark.value ? "dark" : "neutral", fontFamily: "Inter, system-ui, sans-serif" });
  svg.value = (await mermaid.render(`schema-${++n}-${Math.abs(source.length)}`, source)).svg;
}
onMounted(() => {
  void draw();
  watch(isDark, draw);
});
</script>

<template>
  <div v-if="svg" class="mermaid" v-html="svg" />
  <pre v-else class="mermaid">{{ source }}</pre>
</template>
