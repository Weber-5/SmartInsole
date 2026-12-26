<script setup lang="ts">
import { computed, onUnmounted, ref, shallowRef } from 'vue'
import { ChevronFirst, Pause, Play, StepBack, StepForward } from '@lucide/vue'
import { errorMessage } from '../native'
import { pageFeet } from '../monitor'
import { seek, selectRange, type Interval, type TrialCursor, type TrialReview } from '../trial'
import SignalBoard from './SignalBoard.vue'

const props = defineProps<{ page: TrialReview }>()
const emit = defineEmits<{ selection: [value: Interval | undefined]; cursor: [at: string]; row: [recordNo: number] }>()
const id = props.page.snapshot.trialId
const cursor = shallowRef<TrialCursor>()
const current = computed(() => cursor.value?.atNs ?? '0')
const end = props.page.durationNs ?? props.page.untilNs
const playing = ref(false)
const visible = ref(false)
const speed = ref(1)
const jump = ref('0')
const problem = ref('')
const first = ref('0')
const last = ref(seconds(props.page.untilNs))
const selected = shallowRef<Interval>()
const warning = ref('')
const marker = computed(() => props.page.events.find((e) => e.id === cursor.value?.marker))
const feet = computed(() => pageFeet({ ...props.page, rows: cursor.value?.rows ?? [] }).map((foot, i) => ({
  ...foot, status: !props.page.snapshot.devices[i] ? '未采集' : cursor.value?.paused ? '暂停区间'
    : cursor.value?.lost[i] ? '录制中断' : foot.values ? '游标所见末帧' : '尚无观测',
})))
let clock = 0
let request = 0
let rangeRequest = 0
let timer: number | undefined

function seconds(ns: string) {
  const digits = ns.padStart(10, '0')
  return (digits.slice(0, -9) + '.' + digits.slice(-9)).replace(/\.?0+$/, '')
}
function stamp(text: string) {
  const parts = /^(\d{1,10})(?:\.(\d{1,9}))?$/.exec(text.trim())
  if (!parts?.[1]) return
  return String(BigInt(parts[1]) * 1000000000n + BigInt((parts[2] ?? '').padEnd(9, '0')))
}
function pause() {
  playing.value = false
  window.clearTimeout(timer)
  request++
}
async function move(at: string, record = 0, step = 0) {
  const generation = ++request
  problem.value = ''
  try {
    const data = await seek(id, at, record, step)
    if (request !== generation) return
    cursor.value = data
    jump.value = seconds(data.atNs)
    emit('cursor', data.atNs)
    if (step && data.recordNo) emit('row', data.recordNo)
  } catch (e) {
    if (request !== generation) return
    pause()
    problem.value = errorMessage(e)
  }
}
function go(at: string, record = 0) {
  pause()
  if (BigInt(at) > BigInt(end)) {
    problem.value = '跳转时刻超出试次范围。'
    return
  }
  void move(at, record)
}
function goToTime() {
  const value = stamp(jump.value)
  if (value) go(value)
  else problem.value = '请输入非负秒数，最多九位小数。'
}
function advance(step: number) {
  pause()
  const row = cursor.value?.rows.at(-1)
  void move(row?.rxNs ?? current.value, row?.recordNo ?? 0, step)
}
async function tick() {
  if (!playing.value) return
  const now = performance.now()
  const next = Math.min(Number(end), Math.round(Number(current.value) + (now - clock) * 1e6 * speed.value))
  clock = now
  const tickId = request + 1
  await move(String(next))
  if (!playing.value || tickId !== request) return
  if (next >= Number(end)) pause()
  else timer = window.setTimeout(tick, 85)
}
function play() {
  if (playing.value) return pause()
  clock = performance.now()
  playing.value = true
  if (current.value === end) cursor.value = undefined
  void tick()
}
function clearSelection(reset = true) {
  rangeRequest++
  selected.value = undefined
  warning.value = ''
  emit('selection', undefined)
  if (reset) {
    first.value = '0'
    last.value = seconds(props.page.untilNs)
  }
}
async function select() {
  clearSelection(false)
  const fromNs = stamp(first.value)
  const untilNs = stamp(last.value)
  if (!fromNs || !untilNs || BigInt(fromNs) >= BigInt(untilNs) || BigInt(untilNs) > BigInt(props.page.untilNs)) {
    warning.value = '请输入试次内的起止秒数，结束须晚于开始。'
    return
  }
  const generation = ++rangeRequest
  try {
    const result = await selectRange(id, { fromNs, untilNs })
    if (rangeRequest !== generation) return
    selected.value = result
    emit('selection', result)
  } catch (e) {
    if (rangeRequest === generation) warning.value = errorMessage(e)
  }
}
onUnmounted(() => { pause(); rangeRequest++ })
defineExpose({ go })
</script>

<template>
  <section class="playback" aria-label="离线回放">
    <div class="row">
      <h3>离线回放</h3>
      <span class="hint">游标 {{ seconds(current) }} / {{ seconds(end) }} s{{ page.durationNs === null ? ' · 尾部未知' : '' }}</span>
      <button class="link" @click="visible = !visible">{{ visible ? '清除回放图表' : '显示回放图表' }}</button>
    </div>
    <input class="slider" type="range" aria-label="回放游标" :min="0" :max="end" :value="current" step="1"
      @input="go(String(Math.round(($event.target as HTMLInputElement).valueAsNumber)))" />
    <div class="row">
      <div class="inline">
        <button class="icon-button" aria-label="回到起点" @click="go('0')"><ChevronFirst /></button>
        <button class="icon-button" aria-label="上一样本" @click="advance(-1)"><StepBack /></button>
        <button class="primary" @click="play"><Pause v-if="playing" /><Play v-else />{{ playing ? '暂停回放' : '播放' }}</button>
        <button class="icon-button" aria-label="下一样本" @click="advance(1)"><StepForward /></button>
        <select aria-label="回放倍速" v-model="speed">
          <option v-for="n in [0.25, 0.5, 1, 2, 4]" :key="n" :value="n">{{ n }}×</option>
        </select>
      </div>
      <form class="inline" @submit.prevent="goToTime">
        <input aria-label="跳转秒数" v-model="jump" inputmode="decimal" @focus="pause" />
        <button class="secondary">跳转 (s)</button>
      </form>
    </div>
    <p role="status" aria-label="游标位置">
      {{ cursor?.paused ? '暂停区间 · 无正式观测' : cursor?.recordNo ? '游标记录 ' + cursor.recordNo : '当前无观测' }}
      {{ cursor?.lost[0] ? ' · 左脚中断' : '' }}{{ cursor?.lost[1] ? ' · 右脚中断' : '' }}
      <template v-if="marker"> · 最近标记 {{ seconds(marker.atNs) }} s　{{ marker.note }}</template>
    </p>
    <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
    <template v-if="visible">
      <p class="hint">按游标查看两脚各自最近 100 帧，间断处不插值。原始表格可独立翻页。</p>
      <SignalBoard :feet="feet" offline />
    </template>
    <form class="inline range" @submit.prevent="select">
      <label>起点 (s)<input v-model="first" inputmode="decimal" @input="clearSelection(false)" /></label>
      <button type="button" class="link" @click="first = seconds(current); clearSelection(false)">取为起点</button>
      <label>终点 (s)<input v-model="last" inputmode="decimal" @input="clearSelection(false)" /></label>
      <button type="button" class="link" @click="last = seconds(current); clearSelection(false)">取为终点</button>
      <button class="secondary">应用选段</button>
      <button type="button" class="link" @click="clearSelection()">清除选区</button>
    </form>
    <p v-if="warning" class="warning" role="alert">{{ warning }}</p>
    <p v-if="selected" role="status" aria-label="选段摘要">
      [{{ seconds(selected.fromNs) }}, {{ seconds(selected.untilNs) }}) s · 有效 {{ seconds(selected.activeNs) }} s
      · 左 {{ selected.counts[0] }} 帧 · 右 {{ selected.counts[1] }} 帧 · {{ selected.marks }} 个标记 · {{ selected.gaps.length }} 处缺口
    </p>
    <p v-else class="hint">选段包含起点，不含终点。未应用选段时使用整次记录。</p>
  </section>
</template>

<style scoped>
.playback { padding-block: .85rem; border-block: 1px solid var(--line); margin-top: .85rem; }
.slider { width: 100%; accent-color: var(--action); margin-bottom: .45rem; padding: 0; }
.row, .inline { flex-wrap: wrap; }
select { width: auto; min-width: 5rem; }
.range { align-items: end; margin-top: .7rem; gap: .45rem; }
label { display: grid; gap: .32rem; font-size: .88rem; color: var(--muted); }
input:not([type=range]) { width: 9rem; font-variant-numeric: tabular-nums; color: var(--ink); }
p { margin-top: .6rem; font-size: .9rem; }
</style>
