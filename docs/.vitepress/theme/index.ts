import DefaultTheme from 'vitepress/theme'
import type { Theme } from 'vitepress'
import Layout from './Layout.vue'
import BenchChart from './BenchChart.vue'
import './style.css'

export default {
  extends: DefaultTheme,
  Layout,
  enhanceApp({ app }) {
    // Used by the generated docs/guide/performance.md.
    app.component('BenchChart', BenchChart)
  },
} satisfies Theme
