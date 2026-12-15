<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'

type RGB = readonly [number, number, number]

interface Tint {
  core: RGB
  head: RGB
  mid: RGB
  tail: RGB
}

interface Palette {
  cyan: Tint
  blue: Tint
  sparkles: readonly RGB[]
  additive: boolean
  strength: number
  sparkleAlpha: number
}

// Palette drawn from logo.svg: #62bbc7, #6dd1de, #7df0ff, #c2f8ff, plus
// the deeper #5995c1 / #4b7ea3 accents for quieter, bluer comets.
const DARK_PALETTE: Palette = {
  cyan: {
    core: [226, 253, 255],
    head: [125, 240, 255],
    mid: [109, 209, 222],
    tail: [98, 187, 199],
  },
  blue: {
    core: [194, 248, 255],
    head: [89, 149, 193],
    mid: [75, 126, 163],
    tail: [75, 126, 163],
  },
  sparkles: [
    [194, 248, 255],
    [125, 240, 255],
    [89, 149, 193],
  ],
  additive: true,
  strength: 1,
  sparkleAlpha: 0.5,
}

// On light backgrounds the palette shifts toward the deeper blues/teals so the
// trails remain legible without glowing over the hero copy.
const LIGHT_PALETTE: Palette = {
  cyan: {
    core: [75, 126, 163],
    head: [89, 149, 193],
    mid: [98, 187, 199],
    tail: [109, 209, 222],
  },
  blue: {
    core: [75, 126, 163],
    head: [75, 126, 163],
    mid: [89, 149, 193],
    tail: [98, 187, 199],
  },
  sparkles: [
    [89, 149, 193],
    [98, 187, 199],
    [75, 126, 163],
  ],
  additive: false,
  strength: 0.8,
  sparkleAlpha: 0.42,
}

interface Sparkle {
  x: number
  y: number
  size: number
  phase: number
  speed: number
  alpha: number
  color: number
}

interface Comet {
  x: number
  y: number
  ux: number
  uy: number
  speed: number
  length: number
  width: number
  brightness: number
  blue: boolean
  age: number
}

const TAU = Math.PI * 2

function rand(min: number, max: number): number {
  return min + Math.random() * (max - min)
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value))
}

function rgba(color: RGB, alpha: number): string {
  const a = clamp(alpha, 0, 1)
  return `rgba(${color[0]}, ${color[1]}, ${color[2]}, ${a.toFixed(3)})`
}

const canvasEl = ref<HTMLCanvasElement | null>(null)

let ctx: CanvasRenderingContext2D | null = null
let palette: Palette = DARK_PALETTE
let width = 0
let height = 0
let scale = 1
let sparkles: Sparkle[] = []
let comets: Comet[] = []
let elapsed = 0
let spawnTimer = 0.35
let raf = 0
let lastTime = 0
let reduced = false
let motionQuery: MediaQueryList | null = null
let themeObserver: MutationObserver | null = null

function readPalette(): Palette {
  return document.documentElement.classList.contains('dark')
    ? DARK_PALETTE
    : LIGHT_PALETTE
}

function buildSparkles() {
  const count = Math.round(clamp((width * height) / 28000, 14, 48))
  const sizeScale = Math.min(scale, 1.1)

  sparkles = Array.from({ length: count }, () => {
    const big = Math.random() < 0.12
    const roll = Math.random()
    return {
      x: rand(8, Math.max(9, width - 8)),
      y: rand(8, Math.max(9, height - 8)),
      size: (big ? rand(3.2, 4.3) : rand(1.1, 2.5)) * sizeScale,
      phase: rand(0, TAU),
      speed: rand(0.45, 1.25),
      alpha: rand(0.35, 1),
      color: roll < 0.58 ? 0 : roll < 0.83 ? 1 : 2,
    }
  })
}

function spawnComet() {
  const sign = Math.random() < 0.5 ? 1 : -1
  const slope = rand(0.32, 0.58)
  const norm = Math.hypot(1, slope)
  const ux = sign / norm
  const uy = slope / norm
  const blue = Math.random() < 0.26
  const margin = 80 * scale

  let x: number
  let y: number
  if (Math.random() < 0.45) {
    y = -margin
    x =
      sign > 0
        ? rand(-width * 0.05, width * 0.72)
        : rand(width * 0.28, width * 1.05)
  } else {
    x = sign > 0 ? -margin : width + margin
    y = rand(-height * 0.08, height * 0.58)
  }

  comets.push({
    x,
    y,
    ux,
    uy,
    speed: rand(430, 760) * scale,
    length: rand(120, 280) * scale,
    width: rand(1.8, 3.4) * scale,
    brightness: blue ? rand(0.55, 0.82) : rand(0.68, 1),
    blue,
    age: 0,
  })
}

function update(dt: number) {
  spawnTimer -= dt
  if (spawnTimer <= 0) {
    const maxComets = width < 640 ? 2 : 3
    if (comets.length < maxComets) spawnComet()
    spawnTimer = rand(0.8, 1.7)
  }

  const bound = 160 + 320 * scale
  for (let i = comets.length - 1; i >= 0; i--) {
    const comet = comets[i]!
    comet.x += comet.ux * comet.speed * dt
    comet.y += comet.uy * comet.speed * dt
    comet.age += dt

    if (
      comet.age > 10 ||
      comet.x < -comet.length - bound ||
      comet.x > width + comet.length + bound ||
      comet.y > height + comet.length + bound
    ) {
      comets.splice(i, 1)
    }
  }
}

function drawDiamond(context: CanvasRenderingContext2D, x: number, y: number, s: number) {
  context.beginPath()
  context.moveTo(x, y - s)
  context.lineTo(x + s, y)
  context.lineTo(x, y + s)
  context.lineTo(x - s, y)
  context.closePath()
}

function drawSparkle(
  context: CanvasRenderingContext2D,
  sparkle: Sparkle,
  time: number,
  pal: Palette,
) {
  const color = pal.sparkles[sparkle.color]!
  const twinkle = 0.58 + 0.42 * Math.sin(sparkle.phase + time * sparkle.speed)
  const alpha = sparkle.alpha * pal.sparkleAlpha * twinkle

  drawDiamond(context, sparkle.x, sparkle.y, sparkle.size * 2.4)
  context.fillStyle = rgba(color, alpha * 0.16)
  context.fill()

  drawDiamond(context, sparkle.x, sparkle.y, sparkle.size)
  context.fillStyle = rgba(color, alpha)
  context.fill()
}

function drawComet(
  context: CanvasRenderingContext2D,
  comet: Comet,
  tint: Tint,
  pal: Palette,
) {
  const { x, y, ux, uy, length } = comet
  const tailX = x - ux * length
  const tailY = y - uy * length
  const perpX = -uy
  const perpY = ux
  const brightness = comet.brightness * pal.strength

  // Wide, faint underlay gives the tail a soft bloom without canvas blur.
  const bloomWidth = comet.width * 2.5
  const bloomGradient = context.createLinearGradient(x, y, tailX, tailY)
  bloomGradient.addColorStop(0, rgba(tint.head, 0.26 * brightness))
  bloomGradient.addColorStop(0.45, rgba(tint.mid, 0.12 * brightness))
  bloomGradient.addColorStop(1, rgba(tint.tail, 0))
  context.fillStyle = bloomGradient
  context.beginPath()
  context.moveTo(x + perpX * bloomWidth, y + perpY * bloomWidth)
  context.lineTo(tailX, tailY)
  context.lineTo(x - perpX * bloomWidth, y - perpY * bloomWidth)
  context.closePath()
  context.fill()

  // Tapered main tail.
  const tailGradient = context.createLinearGradient(x, y, tailX, tailY)
  tailGradient.addColorStop(0, rgba(tint.core, 0.95 * brightness))
  tailGradient.addColorStop(0.1, rgba(tint.head, 0.72 * brightness))
  tailGradient.addColorStop(0.42, rgba(tint.mid, 0.34 * brightness))
  tailGradient.addColorStop(1, rgba(tint.tail, 0))
  context.fillStyle = tailGradient
  context.beginPath()
  context.moveTo(x + perpX * comet.width, y + perpY * comet.width)
  context.lineTo(tailX, tailY)
  context.lineTo(x - perpX * comet.width, y - perpY * comet.width)
  context.closePath()
  context.fill()

  // Round glow around the head.
  const glowRadius = comet.width * 7
  const headGradient = context.createRadialGradient(x, y, 0, x, y, glowRadius)
  headGradient.addColorStop(0, rgba(tint.core, 0.95 * brightness))
  headGradient.addColorStop(0.16, rgba(tint.head, 0.6 * brightness))
  headGradient.addColorStop(0.48, rgba(tint.mid, 0.18 * brightness))
  headGradient.addColorStop(1, rgba(tint.tail, 0))
  context.fillStyle = headGradient
  context.beginPath()
  context.arc(x, y, glowRadius, 0, TAU)
  context.fill()

  // Crisp core.
  context.fillStyle = rgba(tint.core, 0.95 * brightness)
  context.beginPath()
  context.arc(x, y, Math.max(1, comet.width * 0.55), 0, TAU)
  context.fill()
}

function clearAndPrepareComposite(context: CanvasRenderingContext2D, pal: Palette) {
  context.clearRect(0, 0, width, height)
  context.globalCompositeOperation = pal.additive ? 'lighter' : 'source-over'
}

function draw(time: number) {
  if (!ctx) return
  const pal = palette
  clearAndPrepareComposite(ctx, pal)

  for (const sparkle of sparkles) drawSparkle(ctx, sparkle, time, pal)
  for (const comet of comets) {
    drawComet(ctx, comet, comet.blue ? pal.blue : pal.cyan, pal)
  }

  ctx.globalCompositeOperation = 'source-over'
}

function drawStatic() {
  if (!ctx) return
  const pal = palette
  clearAndPrepareComposite(ctx, pal)

  for (const sparkle of sparkles) drawSparkle(ctx, sparkle, 0, pal)

  const minDim = Math.min(width, height)
  const stillComets: Comet[] = [
    {
      x: width * 0.38,
      y: height * 0.17,
      ux: 0.92,
      uy: 0.39,
      speed: 0,
      length: clamp(minDim * 0.24, 90, 230),
      width: 2.9 * scale,
      brightness: 0.85,
      blue: false,
      age: 0,
    },
    {
      x: width * 0.24,
      y: height * 0.7,
      ux: 0.88,
      uy: 0.47,
      speed: 0,
      length: clamp(minDim * 0.18, 80, 170),
      width: 2.1 * scale,
      brightness: 0.62,
      blue: true,
      age: 0,
    },
  ]
  for (const comet of stillComets) {
    drawComet(ctx, comet, comet.blue ? pal.blue : pal.cyan, pal)
  }

  ctx.globalCompositeOperation = 'source-over'
}

function resizeCanvas() {
  const canvas = canvasEl.value
  if (!canvas || !ctx) return

  width = Math.max(1, canvas.clientWidth)
  height = Math.max(1, canvas.clientHeight)
  scale = clamp(Math.min(width, height) / 820, 0.7, 1.25)

  const dpr = Math.min(window.devicePixelRatio || 1, 2)
  canvas.width = Math.max(1, Math.round(width * dpr))
  canvas.height = Math.max(1, Math.round(height * dpr))
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)

  buildSparkles()
  comets = []
  spawnTimer = 0.35

  if (reduced) drawStatic()
  else draw(elapsed)
}

function frame(now: number) {
  raf = 0
  if (reduced || document.hidden || !ctx) return

  const dt = clamp((now - lastTime) / 1000, 0, 0.05)
  lastTime = now
  elapsed += dt
  update(dt)
  draw(elapsed)

  raf = requestAnimationFrame(frame)
}

function startLoop() {
  if (raf !== 0 || reduced || document.hidden) return
  lastTime = performance.now()
  raf = requestAnimationFrame(frame)
}

function stopLoop() {
  if (raf !== 0) cancelAnimationFrame(raf)
  raf = 0
}

function onVisibilityChange() {
  if (document.hidden) stopLoop()
  else if (!reduced) startLoop()
}

function onMotionChange(event: MediaQueryListEvent) {
  reduced = event.matches
  if (reduced) {
    stopLoop()
    comets = []
    drawStatic()
  } else {
    spawnTimer = 0.35
    startLoop()
  }
}

function onThemeChange() {
  palette = readPalette()
  if (reduced) drawStatic()
  else draw(elapsed)
}

onMounted(() => {
  const canvas = canvasEl.value
  if (!canvas) return
  ctx = canvas.getContext('2d')
  if (!ctx) return

  palette = readPalette()
  motionQuery = window.matchMedia('(prefers-reduced-motion: reduce)')
  reduced = motionQuery.matches

  document.addEventListener('visibilitychange', onVisibilityChange)
  window.addEventListener('resize', resizeCanvas)
  motionQuery.addEventListener('change', onMotionChange)
  themeObserver = new MutationObserver(onThemeChange)
  themeObserver.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ['class'],
  })

  resizeCanvas()
  if (!reduced) startLoop()
})

onBeforeUnmount(() => {
  stopLoop()
  document.removeEventListener('visibilitychange', onVisibilityChange)
  window.removeEventListener('resize', resizeCanvas)
  motionQuery?.removeEventListener('change', onMotionChange)
  themeObserver?.disconnect()
  motionQuery = null
  themeObserver = null
  ctx = null
  sparkles = []
  comets = []
})
</script>

<template>
  <canvas ref="canvasEl" class="comet-sky" aria-hidden="true" role="presentation" />
</template>

<style scoped>
.comet-sky {
  position: fixed;
  inset: 0;
  z-index: 0;
  display: block;
  width: 100%;
  height: 100%;
  pointer-events: none;
}
</style>
