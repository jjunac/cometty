<script setup lang="ts">
// Landing-page performance card; numbers come from the generated benchmark data.
import { withBase } from 'vitepress'
import bench from '../data/performance.json'
import BenchChart from './BenchChart.vue'

const others = ['Terminal.app', 'iTerm2', 'Ghostty', 'kitty']
const measured = bench.measured?.slice(0, 10)

const memory: { series: string[]; seriesLabels?: Record<string, string> } | undefined =
  bench.charts.find((c) => c.id === 'memory')
const memorySeries = memory?.series.find((s) => s.startsWith('tabs_')) ?? 'fresh'
const memoryTitle = `Memory, ${memory?.seriesLabels?.[memorySeries] ?? 'fresh window'}`
</script>

<template>
  <a class="bench-highlights" :href="withBase('/guide/performance')">
    <article class="box">
      <h2 class="title">Light on your Mac</h2>
      <p class="details">
        Benchmarked against {{ others.join(', ') }} on the same Mac with matched window and
        font settings.
      </p>
      <div class="charts">
        <BenchChart id="idle-cpu" title="Idle CPU" compact />
        <BenchChart id="startup" title="Time to first window" compact />
        <BenchChart id="memory" :series="[memorySeries]" :title="memoryTitle" compact />
      </div>
      <p class="foot">
        <span v-if="measured">Measured {{ measured }} on {{ bench.cpu }}; results vary by host.</span>
        <span class="link">Full benchmarks →</span>
      </p>
    </article>
  </a>
</template>

<style scoped>
/* Matches VitePress's VPFeature card so it reads as one of the feature cards. */
.bench-highlights {
  display: block;
  height: 100%;
  border: 1px solid var(--vp-c-bg-soft);
  border-radius: 12px;
  background-color: var(--vp-c-bg-soft);
  color: inherit;
  text-decoration: none;
  transition: border-color 0.25s, background-color 0.25s;
}

.bench-highlights:hover {
  border-color: var(--vp-c-brand-1);
}

.box {
  display: flex;
  flex-direction: column;
  height: 100%;
  padding: 24px;
}

.title {
  margin: 0;
  border: 0;
  padding: 0;
  font-size: 16px;
  font-weight: 600;
  line-height: 24px;
  letter-spacing: normal;
}

.details,
.foot {
  margin: 8px 0 0;
  font-size: 14px;
  font-weight: 500;
  line-height: 24px;
  color: var(--vp-c-text-2);
}

.charts {
  display: grid;
  gap: 20px;
  margin-top: 20px;
}

.foot {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: baseline;
  gap: 4px 16px;
  margin-top: auto;
  padding-top: 20px;
  font-size: 12px;
}

.link {
  font-size: 14px;
  font-weight: 500;
  color: var(--vp-c-brand-1);
}
</style>
