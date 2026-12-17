<script setup lang="ts">
// Horizontal bar chart for one chart spec in docs/.vitepress/data/performance.json, which
// scripts/compare/report.py generates together with the guide page.
import { computed } from 'vue'
import bench from '../data/performance.json'

interface Bar {
  terminal: string
  label: string
  values: (number | null)[]
  ranges: ([number, number] | null)[]
}

interface Chart {
  id: string
  title: string
  unit: string
  better: 'lower' | 'higher'
  digits: number
  whisker: string | null
  series: string[]
  seriesLabels?: Record<string, string>
  bars: Bar[]
}

const props = defineProps<{
  id: string
  /** Only show these series (by name). */
  series?: string[]
  /** Override the chart title. */
  title?: string
  /** Smaller variant for the landing page. */
  compact?: boolean
}>()

const chart = computed(() =>
  (bench.charts as Chart[]).find((c) => c.id === props.id),
)

const groups = computed(() => {
  const c = chart.value
  if (!c) return []
  return c.series
    .map((name, i) => ({
      name,
      rows: c.bars
        .filter((b) => b.values[i] != null)
        .map((b) => ({
          terminal: b.terminal,
          label: b.label,
          value: b.values[i] as number,
          range: b.ranges[i] ?? null,
        })),
    }))
    .filter((g) => g.rows.length && (!props.series || props.series.includes(g.name)))
})

// One scale for every group so grouped bars stay comparable.
const scale = computed(() => {
  let max = 0
  for (const g of groups.value) {
    for (const r of g.rows) {
      max = Math.max(max, r.value, props.compact ? 0 : (r.range?.[1] ?? 0))
    }
  }
  return max || 1
})

const hasWhiskers = computed(
  () => !props.compact && groups.value.some((g) => g.rows.some((r) => r.range)),
)

const scaled = (v: number) => Math.min(100, (v / scale.value) * 100)
const pct = (v: number) => `${scaled(v)}%`
function fmt(v: number) {
  const c = chart.value
  const number = v.toFixed(c?.digits ?? 1)
  const unit = c?.unit
  if (!unit) return number
  return unit === '%' || unit === '/s' ? `${number}${unit}` : `${number}\u00a0${unit}`
}
const valueWidth = computed(() =>
  groups.value.reduce(
    (width, group) => group.rows.reduce((max, row) => Math.max(max, fmt(row.value).length), width),
    0,
  ),
)
</script>

<template>
  <figure
    v-if="chart && groups.length"
    class="bench-chart"
    :class="{ compact }"
    :style="{ '--value-half-width': `${valueWidth / 2}ch` }"
  >
    <figcaption>
      <span class="title">{{ title ?? chart.title }}</span>
      <span class="hint">{{ chart.better }} is better</span>
    </figcaption>
    <div v-for="g in groups" :key="g.name" class="group">
      <div v-if="groups.length > 1" class="group-name">
        {{ chart.seriesLabels?.[g.name] ?? g.name }}
      </div>
      <div
        v-for="r in g.rows"
        :key="r.terminal"
        class="row"
        :class="{ ours: r.terminal === 'cometty' }"
      >
        <span class="name">{{ r.label }}</span>
        <span class="track" :style="{ '--bar-end': `${scaled(r.value)}cqw` }">
          <span class="bar" aria-hidden="true" />
          <span class="value">{{ fmt(r.value) }}</span>
          <span
            v-if="r.range && !compact"
            class="whisker"
            aria-hidden="true"
            :style="{ left: pct(r.range[0]), width: `calc(${pct(r.range[1])} - ${pct(r.range[0])})` }"
          />
        </span>
      </div>
    </div>
    <div v-if="hasWhiskers && chart.whisker" class="note">
      Whiskers: {{ chart.whisker }}
    </div>
  </figure>
</template>

<style scoped>
.bench-chart {
  margin: 16px 0;
  padding: 16px 20px;
  border-radius: 12px;
  background: var(--vp-c-bg-soft);
  font-size: 14px;
  line-height: 20px;
}

figcaption {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  justify-content: space-between;
  gap: 4px 12px;
  margin-bottom: 8px;
}

.title {
  font-weight: 600;
  color: var(--vp-c-text-1);
}

.hint,
.note,
.group-name {
  font-size: 12px;
  color: var(--vp-c-text-2);
}

.group + .group {
  margin-top: 8px;
}

.row {
  display: grid;
  grid-template-columns: minmax(0, 6.5em) minmax(0, 1fr);
  align-items: center;
  gap: 8px;
  padding: 2px 0;
  color: var(--vp-c-text-2);
}

.row.ours {
  color: var(--vp-c-text-1);
  font-weight: 600;
}

.name {
  align-self: end;
  line-height: 14px;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.track {
  container-type: inline-size;
  position: relative;
  height: 30px;
  margin-right: calc(var(--value-half-width) + 4px);
}

.bar {
  position: absolute;
  inset: auto auto 0 0;
  height: 10px;
  width: var(--bar-end);
  min-width: 2px;
  border-radius: 3px;
  background: var(--vp-c-text-3);
  opacity: 0.5;
}

.ours .bar {
  background: var(--vp-c-brand-1);
  opacity: 1;
}

.whisker {
  position: absolute;
  bottom: 5px;
  height: 0;
  border-top: 1px solid var(--vp-c-text-2);
}

.whisker::before,
.whisker::after {
  position: absolute;
  top: -2px;
  height: 5px;
  border-left: 1px solid var(--vp-c-text-2);
  content: '';
}

.whisker::before {
  left: 0;
}

.whisker::after {
  right: 0;
  transform: translateX(100%);
}

.value {
  position: absolute;
  top: 0;
  left: var(--bar-end);
  line-height: 16px;
  /* Center on the tip unless that puts the label before the bar's start. */
  transform: translateX(max(-50%, calc(-1 * var(--bar-end))));
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}

.note {
  margin-top: 8px;
}

.compact {
  margin: 0;
  padding: 0;
  background: none;
  font-size: 13px;
}

.compact figcaption {
  flex-direction: column;
  align-items: flex-start;
  gap: 0;
}

.compact .row {
  padding: 1px 0;
}

.compact .bar {
  height: 10px;
}
</style>
