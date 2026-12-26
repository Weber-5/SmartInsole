<script setup lang="ts">
import { computed, ref, shallowRef } from 'vue'
import { ChevronLeft, ChevronRight, Clock, FolderOpen, RotateCcw } from '@lucide/vue'
import { errorMessage } from '../native'
import { localTime } from '../preview'
import { footName, reviewTrial, scopeName, showTrial, type Interval, type TrialEvent, type TrialReview, type TrialIdentity } from '../trial'
import { pageFeet } from '../monitor'
import ExportDialog from '../components/ExportDialog.vue'
import TrialLibrary from '../components/TrialLibrary.vue'
import TrialPlayback from '../components/TrialPlayback.vue'
import TrialEvents from '../components/TrialEvents.vue'
import SignalBoard from '../components/SignalBoard.vue'

defineEmits<{ repeat: [trial: TrialIdentity, id: string]; monitor: [] }>()
const props = defineProps<{ focus?: string | undefined }>()
const page = shallowRef<TrialReview>()
const selectedId = ref(props.focus)
const player = ref<InstanceType<typeof TrialPlayback>>()
const cursor = ref('0')
const interval = shallowRef<Interval>()
let generation = 0
const busy = ref(true)
const problem = ref('')
const selected = ref(0)
const meta = computed(() => page.value?.snapshot)
const dual = computed(() => meta.value?.side === 'both')
const chart = ref(false)
const feet = computed(() => page.value ? pageFeet(page.value) : [])
const row = computed(() => page.value?.rows[selected.value])
const from = computed(() => page.value?.rows[0]?.recordNo ?? 1)
const columns = ['P1', 'P2', 'P3', 'P4', 'P5', 'P6', 'Ax', 'Ay', 'Az', 'Gx', 'Gy', 'Gz', '电池']

function open(id?: string) {
  generation++
  selectedId.value = id
  page.value = undefined
  chart.value = false
  interval.value = undefined
  cursor.value = '0'
  problem.value = ''
  if (id) void load()
  else busy.value = false
}

async function load(first = 1, index = 0) {
  const id = selectedId.value
  if (!id) return
  const ticket = ++generation
  busy.value = true
  problem.value = ''
  try {
    const result = await reviewTrial(id, first)
    if (ticket !== generation) return
    page.value = result
    selected.value = index
  } catch (e) {
    if (ticket === generation) problem.value = errorMessage(e)
  } finally {
    if (ticket === generation) busy.value = false
  }
}

function selectRow(record: number) {
  const index = Math.max(0, record - 1)
  const start = index - index % 50 + 1
  if (from.value === start && !busy.value) selected.value = index % 50
  else void load(start, index % 50)
}

function inspectRow(index: number) {
  selected.value = index
  if (row.value) player.value?.go(row.value.rxNs, row.value.recordNo)
}

function locate(event: TrialEvent) {
  if (!page.value) return
  const next = event.kind === 'start' || event.kind === 'resume' || event.kind === 'restored'
  player.value?.go(event.atNs)
  selectRow(Math.min(page.value.count, Math.max(1, event.afterRecord + Number(next))))
}

function seconds(ns: string) {
  const value = ns.padStart(10, '0')
  return value.slice(0, -9) + '.' + value.slice(-9)
}

async function openFolder(id: string) {
  try {
    await showTrial(id)
  } catch (e) {
    problem.value = errorMessage(e)
  }
}

</script>

<template>
  <TrialLibrary :current="selectedId" @open="open" />
  <div v-if="problem" role="alert" class="row warning">
    {{ problem }} <button class="link" :disabled="busy" @click="load(from)">重新读取</button>
  </div>
  <section v-if="page && meta" class="record" aria-label="最近试次">
    <header class="row">
      <div>
        <p class="hint">{{ new Date(Number(page.startedMs)).toLocaleString('zh-CN', { hour12: false }) }}
          至 {{ page.endedMs ? localTime(page.endedMs) : '未知' }} ·
          {{ page.state === 'completed' ? '已保存' : '未完成' }} · {{ meta.appVersion }}</p>
        <h2>{{ meta.subject }} · {{ meta.activity }} · 试次 {{ meta.number }}</h2>
      </div>
      <div class="inline">
        <button class="secondary" @click="openFolder(meta.trialId)"><FolderOpen />打开位置</button>
        <ExportDialog :key="meta.trialId" :id="meta.trialId" :number="meta.number" :count="page.count"
          :incomplete="page.state === 'incomplete'" :interval="interval" />
        <button class="primary" @click="$emit('repeat', meta, meta.trialId)"><RotateCcw />再采一次</button>
      </div>
    </header>
    <p v-if="page.state === 'incomplete'" class="warning">
      {{ page.reason || '没有正常结束记录。' }} 已确认至第 {{ page.count }} 帧。
      <template v-if="page.endedMs === null">之后是否有未提交数据、数量与结束时间均未知。</template>
    </p>
    <div class="facts">
      <div><span>采集范围</span><strong>{{ scopeName(meta.side) }}</strong></div>
      <div><span>原始观测</span><strong>{{ page.count.toLocaleString() }} 帧</strong></div>
      <div><span>记录时长</span><strong>{{ page.durationMs === null ? '未知' : (page.durationMs / 1000).toFixed(3) + ' s' }}</strong></div>
      <div v-if="page.activeMs !== null"><span>有效时长</span><strong>{{ (page.activeMs / 1000).toFixed(3) }} s</strong></div>
      <div><span>记录方式</span><strong>{{ meta.rawOnly ? '仅原始数据' : '原始数据和校准参考' }}</strong></div>
    </div>
    <template v-for="(device, i) in meta.devices" :key="i">
      <template v-if="device">
        <p class="hint"><strong :class="i ? 'right' : 'left'">{{ footName(device.side) }} {{ page.counts[i] }} 帧</strong>
          <template v-if="page.footMs"> · 有效 {{ (page.footMs[i]! / 1000).toFixed(3) }} s</template>
          · {{ device.endpoint.port || 'BLE' }} · 代次 {{ device.source.connectionEpoch.slice(0, 8) }}
          · 原始标签 {{ device.wireLabel }} · 足侧核验 {{ device.binding.slice(0, 8) }}
          <template v-if="device.endpoint.config"> · {{ device.endpoint.config.baudRate }} bit/s</template>
          <template v-if="device.source.transport === 'BLE'"> · 订阅 {{ device.source.subscriptionId.slice(0, 8) }}</template>
          · {{ device.drawingLayout ? '273 mm 图纸暂用' : device.layout ? '273 mm 实物已核对' : '点位未核对' }}
        </p>
        <p class="hint" v-if="!meta.rawOnly">校准　
          <template v-for="(ref, key) in device.calibration" :key="key">
            {{ key === 'imu' ? 'IMU' : '归零' }} {{ ref.state === 'ready' ? ref.id.slice(0, 8) : '未启用' }}　
          </template>
        </p>
      </template>
    </template>
    <p class="hint">位置　{{ page.path }}<template v-if="meta.partNo && meta.partNo > 1"> · 共 {{ meta.partNo }} 卷</template></p>
    <p v-if="meta.preferences" class="hint">录制时的偏好　曲线 {{ meta.preferences.seconds }} s · 刷新 {{ meta.preferences.refreshMs }} ms ·
      电压显示 {{ meta.preferences.millivolts ? 'mV' : 'V' }} · 原始值 V</p>
    <p class="hint note" v-if="meta.note">备注　{{ meta.note }}</p>
    <TrialEvents v-if="page.events.length" :id="meta.trialId" :events="page.events" :gaps="page.gaps" :cursor="cursor" :duration-ms="page.durationMs"
      @locate="locate" @saved="load(from, selected)" />
    <TrialPlayback :key="meta.trialId" ref="player" :page="page" @selection="interval = $event"
      @cursor="cursor = $event" @row="selectRow" />
    <div class="row toolbar">
      <h3>原始观测</h3>
      <div class="inline">
        <button class="link" :aria-expanded="chart" @click="chart = !chart">{{ chart ? '收起图表' : '本页图表' }}</button>
        <button class="icon-button" aria-label="上一页原始数据" :disabled="busy || from <= 1" @click="load(Math.max(1, from - 50))"><ChevronLeft /></button>
        <span class="hint">{{ from }}–{{ from + page.rows.length - 1 }} / {{ page.count }}</span>
        <button class="icon-button" aria-label="下一页原始数据" :disabled="busy || from + page.rows.length > page.count"
          @click="load(from + page.rows.length)"><ChevronRight /></button>
      </div>
    </div>
    <template v-if="chart">
      <p class="hint">仅查看当前页。各脚分别展示本页最后一帧，接收时刻可能不同。</p>
      <SignalBoard :feet="feet" offline />
    </template>
    <p class="hint">P1–P6 和电池为 V，A 为 g，G 为 °/s。时间按主机收到帧尾计算。选择记录号查看原文。</p>
    <div class="scroll" tabindex="0">
      <table :aria-label="dual ? '双脚原始数据' : '单脚原始数据'">
        <thead><tr>
          <th>记录号</th><template v-if="dual"><th>足侧</th><th>脚内序号</th></template><th>主机接收</th><th>相对时间 (s)</th><th>块内行</th>
          <th v-for="column in columns" :key="column">{{ column }}</th>
        </tr></thead>
        <tbody>
          <tr v-for="(r, i) in page.rows" :key="r.recordNo" :class="{ chosen: i === selected }" @click="inspectRow(i)">
            <td><button class="link" :aria-pressed="selected === i">{{ r.recordNo }}</button></td>
            <template v-if="dual"><td :class="r.side === 'L' ? 'left' : 'right'">{{ footName(r.side) }}</td><td>{{ r.sideNo }}</td></template>
            <td>{{ localTime(r.unixMs) }}</td><td>{{ seconds(r.rxNs) }}</td><td>{{ r.frameInChunk }}</td>
            <td v-for="(n, j) in [...r.fsrV, ...r.accelerationG, ...r.gyroDps, r.batteryV]" :key="j">{{ n }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <div v-if="row" class="raw">
      <p class="hint">第 {{ row.recordNo }} 条 · 设备时间 {{ row.deviceTick ?? '未提供' }} · 设备序号 {{ row.deviceSeq ?? '未提供' }}<template v-if="page.events.length"> · 第 {{ row.segment }} 段 · 接纳 {{ row.acceptNo }}</template></p>
      <code>{{ row.raw.replaceAll('\r', '\\r').replaceAll('\n', '\\n') }}</code>
    </div>
  </section>
  <p v-else-if="busy" class="hint" role="status">正在读取试次…</p>
  <section v-else-if="!problem" class="empty-state">
    <Clock aria-hidden="true" />
    <h2>暂无实验记录</h2>
    <p>可清空筛选或在保存试次后返回这里复核。</p>
    <button class="secondary" @click="$emit('monitor')">返回实时监测</button>
  </section>
</template>

<style scoped>
.record { padding-block: 1rem; min-width: 0; overflow-wrap: anywhere; }
.row { flex-wrap: wrap; }
h2 { margin-top: .3rem; }
.facts { display: grid; grid-template-columns: repeat(auto-fit, minmax(8rem, 1fr)); gap: 1rem; padding: 1rem; background: var(--sidebar); border-radius: 12px; margin-block: 1rem; }
.facts span { display: block; font-size: .85rem; color: var(--muted); margin-bottom: .35rem; }
.note { white-space: pre-wrap; }
.toolbar { border-top: 1px solid var(--line); margin-top: .85rem; padding-top: .5rem; }
.scroll { margin-block: .55rem; max-height: 38vh; overflow: auto; border: 1px solid var(--line); border-radius: 10px; }
table { font-size: .9rem; font-variant-numeric: tabular-nums; border-spacing: 0; width: 100%; white-space: nowrap; text-align: right; }
th, td { padding: .35rem .7rem; border-bottom: 1px solid var(--line); background: var(--paper); }
th { position: sticky; top: 0; background: var(--soft); z-index: 1; }
th:first-child, td:first-child { position: sticky; left: 0; }
th:first-child { z-index: 2; }
tbody tr { cursor: pointer; }
tr:hover td { background: var(--sidebar); }
tr.chosen td { background: var(--tint); }
td button { min-height: 0; padding-block: .2rem; margin-left: auto; }
code { font-size: .88rem; white-space: pre-wrap; }
</style>
