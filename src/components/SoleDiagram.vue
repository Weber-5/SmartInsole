<script setup lang="ts">
import { ref, useId, watch, watchEffect } from 'vue'
import { weights } from '../signals'
import { footName } from '../trial'

const props = defineProps<{ side: 'L' | 'R'; points: number[][]; delta?: number[] | undefined }>()
const clip = useId()
const surface = ref<HTMLCanvasElement>()
// Only the outline is reflected. Point coordinates are already per physical side.
const outline = 'M54 0 C71 0 83 11 90 31 C99 53 96 72 89 94 C82 117 76 136 80 168 C83 193 88 221 84 244 C81 264 68 273 52 273 C26 273 17 254 16 230 C16 201 15 180 11 160 C6 136 -3 112 1 81 C5 48 7 23 28 9 Q40 0 54 0Z'
const palette = [[232, 244, 252], [91, 193, 232], [42, 196, 154], [255, 215, 79], [245, 125, 49], [185, 35, 65]]
let lookup: Float32Array | undefined
watch(() => props.points, () => { lookup = undefined }, { flush: 'sync' })

watchEffect(() => {
  const ctx = surface.value?.getContext('2d')
  const delta = props.delta
  if (!ctx || !delta) return
  const { width, height } = ctx.canvas
  const frame = ctx.createImageData(width, height)
  if (!lookup) {
    lookup = new Float32Array(width * height * 6)
    for (let i = 0; i < width * height; i++) {
      lookup.set(weights(props.points, (i % width + .5) * 95.5 / width, Math.floor(i / width) + .5), i * 6)
    }
  }
  for (let i = 0; i < width * height; i++) {
    let value = 0
    for (let n = 0; n < 6; n++) value += lookup[i * 6 + n]! * delta[n]!
    const scale = Math.min(value / 3.3, 1) * (palette.length - 1)
    const lo = Math.min(Math.floor(scale), palette.length - 2)
    for (let c = 0; c < 3; c++) {
      const a = palette[lo]![c]!
      frame.data[i * 4 + c] = a + (palette[lo + 1]![c]! - a) * (scale - lo)
    }
    frame.data[i * 4 + 3] = 255
  }
  ctx.putImageData(frame, 0, 0)
}, { flush: 'post' })
</script>

<template>
  <svg viewBox="-2 -2 99.5 277" role="img" :aria-label="footName(side) + (delta ? '相对压降热力图' : '六点位置')">
    <defs>
      <clipPath :id="clip"><path :d="outline" :transform="side === 'R' ? 'translate(95.5 0) scale(-1 1)' : undefined" /></clipPath>
    </defs>
    <path :d="outline" :transform="side === 'R' ? 'translate(95.5 0) scale(-1 1)' : undefined"
      fill="currentColor" fill-opacity=".06" stroke="currentColor" stroke-opacity=".55" stroke-width="1.4" />
    <g v-if="delta" :clip-path="'url(#' + clip + ')'">
      <foreignObject width="95.5" height="273">
        <canvas ref="surface" width="96" height="273" aria-hidden="true"></canvas>
      </foreignObject>
    </g>
    <g v-for="(p, i) in points" :key="i" :transform="'translate(' + p.join(' ') + ')'">
      <title>P{{ i + 1 }}{{ delta ? ' · ' + delta[i]?.toFixed(4) + ' V' : '' }}</title>
      <circle :r="delta ? 3 : 10" :fill="delta ? '#fff' : 'currentColor'" :stroke="delta ? '#253542' : 'none'" />
      <text v-if="!delta" text-anchor="middle" y="3.2" font-weight="650" font-size="9" fill="var(--paper)">P{{ i + 1 }}</text>
    </g>
  </svg>
</template>

<style scoped>
svg { display: block; height: 100%; width: 100%; min-height: 0; }
canvas { display: block; width: 100%; height: 100%; }
</style>
