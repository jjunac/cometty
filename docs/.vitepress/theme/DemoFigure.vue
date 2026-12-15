<script setup lang="ts">
// Public asset path; kept as a binding so Vite does not try to resolve it
// from the theme folder during a build that has not generated the GIF yet.
const demoSrc = '/demo/cometty-demo.gif'
</script>

<template>
  <img
    class="demo-image"
    :src="demoSrc"
    alt="Animated tour of cometty: splitting a tab into panes, opening a theme demo tab, and searching scrollback."
    width="1100"
    height="734"
    decoding="async"
  />
</template>

<style scoped>
.demo-image {
  display: block;
  width: 100%;
  height: auto;
  border: 1px solid var(--vp-c-divider);
  border-radius: 12px;
  background: var(--vp-c-bg-soft);
  box-shadow: 0 24px 60px -20px rgba(0, 0, 0, 0.45);
}
</style>
