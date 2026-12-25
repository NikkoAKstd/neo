<script setup lang="ts">
// Le mot « neo » composé par la pluie : la scène de la bannière du README, dessinée en direct à la largeur de l'écran.
import { onBeforeUnmount, onMounted, ref } from "vue";

import { CAP, FRAMES, LOOP, scene, STEM, WORD } from "../../../scripts/brand/scene.mjs";

const host = ref<HTMLElement>();
const H = 268;
let stop = () => {};

onMounted(() => {
  const el = host.value!;
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  let timer = 0;
  let width = 0;
  let visible = true;
  let draw: (t: number) => HTMLCanvasElement;
  let frame = 0;

  const build = () => {
    // Le dessin garde sa taille ; sous 460 px de large, il est réduit pour que le mot tienne.
    const W = Math.max(460, Math.ceil(el.clientWidth));
    if (W === width) return;
    width = W;
    draw = scene({ W, H, SCALE: 2, LOOP, FRAMES, CAP, STEM, WORD: { ...WORD, x: Math.round((W - WORD.w) / 2), y: 54 }, frame: false });
    const cv = draw((frame * LOOP) / FRAMES);
    cv.style.width = `${(W / el.clientWidth) * 100}%`;
    el.replaceChildren(cv);
    if (W > el.clientWidth) cv.style.width = "100%";
  };
  const run = () => {
    clearInterval(timer);
    if (visible && !document.hidden && !still.matches) timer = window.setInterval(() => draw(((frame = (frame + 1) % FRAMES) * LOOP) / FRAMES), (LOOP / FRAMES) * 1000);
  };

  const size = new ResizeObserver(build);
  const seen = new IntersectionObserver(([e]) => {
    visible = e.isIntersecting;
    run();
  });
  build();
  run();
  size.observe(el);
  seen.observe(el);
  document.addEventListener("visibilitychange", run);
  still.addEventListener("change", run);
  stop = () => {
    clearInterval(timer);
    size.disconnect();
    seen.disconnect();
    document.removeEventListener("visibilitychange", run);
    still.removeEventListener("change", run);
  };
});
onBeforeUnmount(() => stop());
</script>

<template>
  <div ref="host" class="rain" aria-hidden="true" />
</template>
