<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { Eye, EyeOff } from '@lucide/vue'
import { useTraces, type SignalFoot } from '../monitor'
import { bucket, series, type Kind } from '../signals'
import { preferences } from '../preferences'
import { formatReading } from '../preview'
import { footName, type TrialIdentity } from '../trial'

const props = defineProps<{ feet: SignalFoot[]; offline: boolean }>()
const visible = ref(true)
const refresh = ref<number>(preferences.value.refreshMs)
const scope = ref<TrialIdentity['side']>('both')
const kind = ref<Kind>(props.feet.some((f) => f.baseline) ? 'relative' : 'voltage')
const channel = ref(0)
const seconds = ref(props.offline ? 0 : preferences.value.seconds)
watch(preferences, (value) => {
  if (!props.offline) {
    seconds.value = value.seconds
    refresh.value = value.refreshMs
  }
})
const volts = computed(() => preferences.value.millivolts ? 'mV' : 'V')
const axis = computed(() => kind.value === 'acceleration' || kind.value === 'gyro')
const unit = computed(() => kind.value === 'acceleration' ? 'g' : kind.value === 'gyro' ? '°/s' : volts.value)
const label = computed(() => axis.value ? ['X', 'Y', 'Z'][channel.value - 1] : channel.value ? 'P' + channel.value : '六点合计')
watch(axis, (imu) => { channel.value = imu ? 1 : 0 }, { flush: 'sync' })
watch(() => props.feet.some((f) => f.baseline), (available) => {
  if (!available && kind.value === 'relative') kind.value = 'voltage'
})

const plot = ref<SVGSVGElement>()
const width = ref(400)
let size: ResizeObserver | undefined
onMounted(() => {
  size = new ResizeObserver(([entry]) => { if (entry?.contentRect.width) width.value = entry.contentRect.width })
  if (plot.value) size.observe(plot.value)
})
onUnmounted(() => size?.disconnect())

const enabled = computed(() => !props.offline && visible.value && props.feet.some((f) => f.ticket))
const { data, error } = useTraces(enabled, refresh)
const chart = computed(() => {
  if (!visible.value) return
  const lanes = props.feet.map((foot, i) => {
    const trace = data.value?.feet[i]
    const rows = foot.rows ?? (trace && trace.pin.ticket === foot.ticket ? trace.rows : [])
    return { foot, rows }
  })
  const end = data.value?.nowMs ?? Math.max(...lanes.map(({ rows }) => rows.at(-1)?.ms ?? 0))
  const start = seconds.value ? end - 1000 * seconds.value : Math.min(end - 1, ...lanes.map(({ rows }) => rows[0]?.ms ?? end))
  const span = end - start
  const lines = lanes.filter(({ foot }) => scope.value === 'both' || scope.value === foot.side.short)
    .map(({ foot, rows }) => ({
      foot, values: series(rows, kind.value, channel.value, foot.baseline, start, end),
    }))
  if (unit.value === 'mV') {
    for (const line of lines) for (const point of line.values) point.v *= 1000
  }
  let min = Infinity
  let max = -Infinity
  for (const line of lines) {
    for (const { v } of line.values) {
      min = Math.min(min, v)
      max = Math.max(max, v)
    }
  }
  const empty = !Number.isFinite(min)
  if (empty) { min = 0; max = 1 }
  const space = Math.max((max - min) * .1, .005)
  min -= space
  max += space
  if (kind.value === 'relative') min = Math.max(0, min)
  const paths = lines.map(({ foot, values }) => {
    const parts = bucket(values, start, end, width.value)
    const d = parts.map((part) => 'M' + part.map(({ ms, v }) =>
      ((ms - start) / span * width.value).toFixed(2) + ' ' + ((max - v) / (max - min) * 150).toFixed(2)
    ).join('L') + (part.length === 1 ? 'h0.1' : '')).join('')
    const last = values.at(-1)?.v
    return { side: foot.side, d, count: values.length, value: last === undefined ?
      kind.value === 'relative' && !foot.baseline ? '无基线' : '无数据' : formatReading(last, 3) + ' ' + unit.value }
  })
  return { empty, paths, min, max, span, end }
})
</script>

<template>
  <section aria-label="通道曲线" class="chart">
    <header class="row">
      <h3>通道曲线</h3>
      <button class="link" :aria-expanded="visible" @click="visible = !visible">
        <component :is="visible ? EyeOff : Eye" aria-hidden="true" />{{ visible ? '隐藏曲线' : '显示曲线' }}
      </button>
    </header>
    <div v-show="visible">
      <div class="row filters">
        <select aria-label="曲线足侧" v-model="scope">
          <option value="both">双脚</option><option value="L">左脚</option><option value="R">右脚</option>
        </select>
        <select aria-label="信号类型" v-model="kind">
          <option value="voltage">原始电压 ({{ volts }})</option><option value="relative">相对压降 ({{ volts }})</option>
          <option value="acceleration">加速度 (g)</option><option value="gyro">角速度 (°/s)</option>
        </select>
        <select aria-label="曲线通道" v-model="channel">
          <template v-if="axis"><option v-for="(name, i) in ['X', 'Y', 'Z']" :key="name" :value="i + 1">{{ name }} 轴</option></template>
          <template v-else>
            <option :value="0">六点合计</option>
            <option v-for="n in 6" :key="n" :value="n">P{{ n }}</option>
          </template>
        </select>
      </div>
      <div class="legend">
        <span v-for="line in chart?.paths" :key="line.side.id" :class="line.side.id">
          {{ footName(line.side.short) }} {{ line.value }} · {{ line.count }} 帧
        </span>
      </div>
      <div class="plot">
        <div class="ticks">
          <span v-for="n in 5" :key="n">{{ chart && !chart.empty ? formatReading(chart.max - (n - 1) * (chart.max - chart.min) / 4, 3) : '—' }}</span>
        </div>
        <svg ref="plot" :viewBox="'0 0 ' + width + ' 150'" preserveAspectRatio="none" role="img" :aria-label="label + '曲线，单位 ' + unit">
          <line v-for="n in 5" :key="n" x1="0" :x2="width" :y1="(n-1)*37.5" :y2="(n-1)*37.5" />
          <path v-for="line in chart?.paths" :key="line.side.id" :class="line.side.id" :d="line.d"
            :aria-label="line.side.label + ' ' + line.count + ' 帧'" vector-effect="non-scaling-stroke" />
        </svg>
        <p v-if="chart?.empty" class="hint">{{ error || (kind === 'relative' ? '等待已归零的有效数据' : '当前窗口无有效数据') }}</p>
        <div v-if="chart" class="times">
          <span v-for="n in 3" :key="n">{{ ((offline ? chart.end : 0) / 1000 - chart.span / 2000 * (3 - n)).toFixed(offline ? 3 : 1) }} s</span>
        </div>
      </div>
      <div class="row controls">
        <span class="hint">{{ offline ? '试次相对时间' : '距当前时刻' }}</span>
        <select aria-label="曲线时间窗" v-model="seconds">
          <option v-if="offline" :value="0">整页</option>
          <option v-for="s in [5, 10, 30]" :key="s" :value="s">{{ s }} 秒</option>
        </select>
        <select v-if="!offline" aria-label="曲线刷新间隔" v-model="refresh">
          <option :value="160">刷新 160 ms</option><option :value="500">刷新 500 ms</option>
        </select>
      </div>
    </div>
    <p v-if="!visible" class="hint">{{ offline ? '本页观测保留原序。' : '已隐藏。曲线显示设置不影响原始录制。' }}</p>
  </section>
</template>

<style scoped>
.chart { min-width: 0; font-variant-numeric: tabular-nums; }
.filters { display: grid; grid-template-columns: .75fr 1.35fr 1fr; gap: .4rem; margin-top: .45rem; }
select { font-size: .86rem; padding: .32rem .25rem; min-height: 2.1rem; }
button { font-size: .88rem; padding: .25rem; }
.legend, .controls { display: flex; gap: .6rem; align-items: center; flex-wrap: wrap; }
.legend { font-size: .84rem; margin-block: .85rem 1.25rem; gap: .3rem .95rem; }
.legend span::before { content: ''; display: inline-block; width: 1.2rem; border-top: 2px solid; vertical-align: middle; margin-right: .3rem; }
.legend .right::before { border-top-style: dashed; }
.plot { display: grid; grid-template-columns: auto minmax(0,1fr); gap: .5rem; font-size: .78rem; color: var(--muted); }
.ticks, .times { display: flex; justify-content: space-between; }
.ticks { flex-direction: column; text-align: right; margin-block: -.55em; }
.times { grid-column: 2; }
.plot svg, .plot p { grid-area: 1 / 2; }
.plot svg { width: 100%; height: clamp(126px, 21vh, 230px); border-left: 1px solid var(--line); }
.plot line { stroke: var(--line); stroke-dasharray: 4 4; }
.plot path { fill: none; stroke: currentColor; stroke-linecap: round; stroke-linejoin: round; stroke-width: 2; }
.plot path.right { stroke-dasharray: 6 4; }
.plot p { place-self: center; background: var(--paper); font-size: .9rem; padding: 4px; }
.controls { margin-top: .9rem; justify-content: flex-end; }
.controls .hint { margin-right: auto; }
.controls select { width: auto; }
</style>
