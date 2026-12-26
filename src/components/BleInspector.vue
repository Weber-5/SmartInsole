<script setup lang="ts">
import { computed, ref, shallowRef } from 'vue'
import { ChevronLeft, ChevronRight, FileSearch, X } from '@lucide/vue'
import { featureLabel, inspectBleSample, listBleSamples, type Review } from '../ble'
import { errorMessage } from '../native'
import { formatReading, localTime } from '../preview'

const dialog = ref<HTMLDialogElement>()
const samples = shallowRef<Awaited<ReturnType<typeof listBleSamples>>>([])
const selected = ref('')
const page = shallowRef<Review>()
const current = ref(1)
const target = ref(1)
const pending = ref(false)
const problem = ref('')
const total = computed(() => page.value ? page.value.frames + page.value.invalid : 0)
const row = computed(() => page.value?.rows[current.value - page.value.start])
const nextError = computed(() => {
  const p = page.value
  if (!p?.firstError) return
  const i = p.rows.findIndex((item, index) => item.error && index + p.start > current.value)
  return i < 0 ? p.nextError ?? p.firstError : p.start + i
})

let revision = 0
function reset() {
  revision++
  page.value = undefined
  problem.value = ''
  pending.value = false
  current.value = target.value = 1
}

async function load<T>(task: Promise<T>, apply: (result: T) => void) {
  const sent = ++revision
  pending.value = true
  problem.value = ''
  try {
    const response = await task
    if (sent === revision) apply(response)
  } catch (error) {
    if (sent === revision) {
      page.value = undefined
      problem.value = errorMessage(error)
    }
  } finally {
    if (sent === revision) pending.value = false
  }
}

function open() {
  samples.value = []
  selected.value = ''
  dialog.value?.showModal()
  load(listBleSamples(), (items) => { samples.value = items })
}

function go(line: number) {
  if (pending.value || !selected.value || !Number.isInteger(line) || line < 1) return
  const p = page.value
  if (p && p.rows[line - p.start]) {
    current.value = target.value = line
    return
  }
  load(inspectBleSample(selected.value, line), (result) => {
    page.value = result
    current.value = target.value = line
  })
}

function marker(step: number | null) {
  if (step === null) return '跨标记'
  if (!step) return '空载'
  return '第 ' + Math.ceil(step / 2) + ' 点' + (step % 2 ? '按下' : '松开')
}

function jump(event: Event) {
  const select = event.target as HTMLSelectElement
  go(Number(select.value))
  select.value = ''
}
</script>

<template>
  <button class="secondary" aria-haspopup="dialog" @click="open">
    <FileSearch aria-hidden="true" />还原蓝牙留样
  </button>
  <dialog ref="dialog" aria-labelledby="review-title" :aria-busy="pending" @close="reset">
    <header class="row">
      <h2 id="review-title">蓝牙留样还原</h2>
      <button class="icon-button" aria-label="关闭留样还原" @click="dialog?.close()"><X aria-hidden="true" /></button>
    </header>
    <p class="hint">选择已核对的完整 T04 留样。仅在本机按 L/R 开头、CRLF 结尾的 14 字段文本读取。</p>
    <div class="row choose">
      <select aria-label="蓝牙留样文件" v-model="selected" :disabled="!samples.length || pending" @change="reset">
        <option disabled value="">{{ samples.length ? '选择留样编号与文件时间' : pending ? '读取中…' : '暂无完整蓝牙留样' }}</option>
        <option v-for="item in samples" :key="item.id" :value="item.id">
          {{ item.id.slice(0, 8) }} · {{ new Date(item.modifiedMs).toLocaleString('zh-CN', { hour12: false }) }}
        </option>
      </select>
      <button class="primary" :disabled="!selected || pending" @click="reset(); go(1)">按 14 字段还原</button>
    </div>
    <p v-if="pending && !page" class="hint" role="status">正在核对留样…</p>
    <p v-else-if="problem" class="warning" role="alert">{{ problem }}</p>
    <template v-if="page">
      <div class="row info">
        <strong :class="page.source.tentativeSide">留样选择 · {{ page.source.tentativeSide === 'left' ? '左脚' : '右脚' }}</strong>
        <span role="status" aria-label="还原统计">
          {{ page.notifications }} 条通知 · {{ page.frames }} 帧 · 异常 {{ page.invalid }}
          · 连接提示 {{ page.notices }} · 调频回复 {{ page.replies }}
        </span>
      </div>
      <p v-if="!page.frames" class="warning" role="alert">没有可还原的 14 字段帧，请复核原始协议和留样来源。</p>
      <template v-if="row">
        <div class="row controls">
          <form class="inline" @submit.prevent="go(target)">
            <button type="button" aria-label="上一行" class="secondary" :disabled="pending || current === 1"
              @click="go(current - 1)"><ChevronLeft aria-hidden="true" /></button>
            <input aria-label="留样行号" type="number" min="1" :max="total" required v-model.number="target" :disabled="pending" />
            <span class="muted">/ {{ total }}</span>
            <button type="submit" class="secondary" :disabled="pending">跳转</button>
            <button type="button" aria-label="下一行" class="secondary" :disabled="pending || current === total"
              @click="go(current + 1)"><ChevronRight aria-hidden="true" /></button>
          </form>
          <div class="inline">
            <button v-if="nextError" class="link" :disabled="pending || current === nextError"
              @click="go(nextError)">下一异常行</button>
            <select aria-label="跳到标记后首帧" :disabled="pending || !page.frames" @change="jump">
              <option value="" disabled selected>跳到标记后首帧</option>
              <option v-for="(n, index) in page.steps" :key="index" :value="n" :disabled="!n">{{ marker(index) }}</option>
            </select>
          </div>
        </div>
        <div class="row info" aria-label="当前留样行">
          <strong>第 {{ current }} 行 · {{ marker(row.step) }}<template v-if="row.label"> · 报文 {{ row.label }}</template></strong>
          <span class="hint">主机接收 {{ localTime(row.unixMs) }}</span>
          <span v-if="row.values">电池 {{ formatReading(row.values.batteryV, 2) }} V</span>
        </div>
        <div v-if="row.values" class="readings">
          <table aria-label="六路原始电压">
            <thead><tr><th v-for="n in 6" :key="n" scope="col">P{{ n }} (V)</th></tr></thead>
            <tbody><tr><td v-for="(v, i) in row.values.fsrV" :key="i">{{ formatReading(v) }}</td></tr></tbody>
          </table>
          <table aria-label="六轴原始信号">
            <thead><tr>
              <th v-for="axis in ['X','Y','Z']" :key="axis" scope="col">A{{ axis }} (g)</th>
              <th v-for="axis in ['X','Y','Z']" :key="axis" scope="col">G{{ axis }} (°/s)</th>
            </tr></thead>
            <tbody><tr>
              <td v-for="(v, i) in [...row.values.accelerationG, ...row.values.gyroDps]" :key="i">{{ formatReading(v) }}</td>
            </tr></tbody>
          </table>
          <p class="hint">P1–P6 依次对应 FSR0–FSR5。标记按操作顺序编号。本批实测左脚发 R，右脚发 L，换设备请重新核对。</p>
        </div>
        <p v-else class="warning" role="alert">异常行 · {{ row.error }}
          <template v-if="row.truncated">，仅显示开头 513 字节，完整内容请按通知序号回查原文件。</template>
        </p>
        <p class="hint trace">原文第 {{ row.lineNo }} 行 · 通知 {{ row.firstSeq }}<template v-if="row.firstSeq !== row.seq">–{{ row.seq }}</template>
          · 记录 {{ row.recordNo }} · 块内第 {{ row.inBlock }} 行 · rxNs {{ row.rxNs }} · unixMs {{ row.unixMs }}</p>
        <code aria-label="原始载荷">{{ JSON.stringify(row.raw).slice(1, -1) }}</code>
      </template>
      <details class="hint">
        <summary>来源 {{ page.source.sourceId.slice(0, 8) }} · 连接代次 {{ page.source.connectionEpoch.slice(0, 8) }}
          · 订阅 {{ page.source.subscriptionId.slice(0, 8) }}</summary>
        <p>留样 T04-{{ page.source.sampleId }}.jsonl</p>
        <p>主机会话 {{ page.source.hostSession }} · 来源 {{ page.source.sourceId }}</p>
        <p>连接代次 {{ page.source.connectionEpoch }} · 订阅 {{ page.source.subscriptionId }}</p>
        <p>{{ featureLabel(page.source.feature) }}</p>
        <p>列表只计数据和异常行。原文行序还包括连接提示与调频回复。同一通知内结束的多行共用记录号与接收时间。</p>
      </details>
    </template>
  </dialog>
</template>

<style scoped>
dialog { width: min(1000px, 94vw); max-height: 94vh; font-variant-numeric: tabular-nums; }
dialog:has(.controls) { height: min(41rem, 94vh); }
header { margin-bottom: 6px; }
.choose, .controls { margin-block: 14px; }
.info, .controls { flex-wrap: wrap; }
.info { font-size: .96rem; }
.controls { padding-block: 12px; border-block: 1px solid var(--line); }
.controls button { padding-inline: .7rem; }
.controls input[type="number"] { width: 6rem; }
.controls select { width: auto; }
.readings { margin-top: 12px; overflow-x: auto; }
table { border-collapse: collapse; width: 100%; }
th, td { width: calc(100% / 6); padding: 7px 4px; text-align: center; white-space: nowrap; }
th { background: var(--soft); color: var(--muted); font-size: .88rem; font-weight: 600; }
td { padding-block: 9px; }
.trace, code, details { margin-top: 10px; overflow-wrap: anywhere; user-select: text; }
code { display: block; padding: 10px 12px; border-radius: 8px; background: var(--sidebar); font: .87rem/1.45 Consolas, monospace; }
details p { margin-top: .35rem; }
@media (max-height: 700px) {
  dialog { padding: 1rem 1.4rem; }
  .controls, .choose { margin-block: 9px; }
  .controls, th, td { padding-block: 6px; }
}
</style>
