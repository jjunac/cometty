<script setup lang="ts">
// Replaces VitePress's VPHomeFeatures (aliased in config.mts) so the benchmark
// card sits in the same grid as the frontmatter feature cards.
import { useData } from 'vitepress'
import VPFeature from 'vitepress/dist/client/theme-default/components/VPFeature.vue'
import BenchHighlights from './BenchHighlights.vue'

const { frontmatter: fm } = useData()
</script>

<template>
  <div v-if="fm.features" class="VPHomeFeatures home-features">
    <div class="container">
      <div class="feature-cards">
        <div v-for="feature in fm.features" :key="feature.title">
          <VPFeature
            :icon="feature.icon"
            :title="feature.title"
            :details="feature.details"
            :link="feature.link"
            :link-text="feature.linkText"
            :rel="feature.rel"
            :target="feature.target"
          />
        </div>
      </div>
      <BenchHighlights />
    </div>
  </div>
</template>

<style scoped>
/* Same outer spacing as VitePress's VPFeatures. */
.home-features {
  padding: 0 24px;
}

.container {
  margin: 0 auto;
  max-width: 1152px;
}

.container,
.feature-cards {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 16px;
}

@media (min-width: 640px) {
  .home-features {
    padding: 0 48px;
  }

  .feature-cards {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (min-width: 960px) {
  .home-features {
    padding: 0 64px;
  }
  .container {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
