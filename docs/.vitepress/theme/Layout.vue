<script setup lang="ts">
import DefaultTheme from 'vitepress/theme'
import CometSky from './CometSky.vue'
import DemoFigure from './DemoFigure.vue'

const { Layout } = DefaultTheme
</script>

<template>
  <Layout>
    <template #home-hero-before>
      <CometSky />
    </template>
    <template #home-hero-image>
      <DemoFigure />
    </template>
  </Layout>
</template>

<style>
/* Keep the decorative comet canvas (z-index 0) below the landing content. */
#app .VPHome {
  position: relative;
}

#app .VPHome > .VPHero,
#app .VPHome > .VPHomeFeatures,
#app .VPHome > .VPHomeContent {
  position: relative;
  z-index: 1;
}

/* Replace VitePress's fixed circular hero-image treatment with a wide demo
   frame that keeps the hero text first on narrow screens. */
#app .VPHero.VPHomeHero .image-bg {
  display: none;
}

#app .VPHero.VPHomeHero .main {
  order: 1;
}

#app .VPHero.VPHomeHero .image {
  order: 2;
  margin: 32px 0 0;
}

#app .VPHero.VPHomeHero .image-container {
  display: block;
  width: 100%;
  max-width: 560px;
  height: auto;
  margin: 0 auto;
  transform: none;
}

@media (min-width: 960px) {
  #app .VPHero.VPHomeHero .main {
    flex: 1 1 50%;
    width: auto;
    max-width: none;
  }

  #app .VPHero.VPHomeHero .name,
  #app .VPHero.VPHomeHero .text {
    max-width: none;
    font-size: 42px;
    line-height: 50px;
  }

  #app .VPHero.VPHomeHero .tagline {
    max-width: 480px;
    font-size: 19px;
    line-height: 29px;
  }

  #app .VPHero.VPHomeHero .image {
    display: flex;
    flex: 1 1 50%;
    align-items: center;
    justify-content: center;
    margin: 0;
  }

  #app .VPHero.VPHomeHero .image-container {
    max-width: none;
  }
}
</style>
