<script setup lang="ts">
import { computed, ref, shallowRef, watchEffect } from 'vue'
import { CircleStop, Flag, FolderOpen, Pause, Play, RotateCcw, X } from '@lucide/vue'
import { errorMessage } from '../native'
import { localTime } from '../preview'
import { calibrating, type Foot } from '../binding'
import { causeName, restoreFoot, isActive, phaseName, scopeName, showTrial, trialControl, trialEvents, type Control, type TrialEvent, type TrialProgress } from '../trial'

import ExportDialog from './ExportDialog.vue'
import TrialEvents from './TrialEvents.vue'

const props = defineProps<{ trial: TrialProgress; feet: Foot[] }>()
defineEmits<{ review: []; repeat: []; devices: [] }>()
const live = computed(() => isActive(props.trial))
const pending = ref(false)
const problem = ref('')

const confirm = ref<HTMLDialogElement>()
const restore = ref<HTMLDialogElement>()
const chosen = ref<Foot>()
const queued = computed(() => props.trial.accepted - props.trial.committed)
const overloaded = computed(() => queued.value >= 256 || (queued.value > 0 && props.trial.pendingMs >= 500))
const received = computed(() => props.trial.received[0] + props.trial.received[1])
const serialConflict = computed(() => live.value && props.trial.phase !== 'finalizing'
  && props.trial.lost.some(Boolean) && props.feet.some((foot) => !foot.link && foot.conflict))

function recoveryStep(i: number) {
  const foot = props.feet[i]
  const old = props.trial.draft.inputs[i]
  if (!foot?.epoch) return '重连原设备'
  if (!foot.reading?.latest || foot.reading.interrupted) return '检查来源'
  const check = foot.check
  if (!check?.verified || !check.receipt || check.receipt === old?.receipt || check.ticket === old?.ticket) return '重新核验'
  const { pressure, imu } = check.calibration
  if (calibrating(check.calibration)) return '等待校准'
  if (!props.trial.draft.rawOnly && (pressure.state !== 'ready' || imu.state !== 'ready')) return '归零与校准'
  return '恢复'
}

const canRestore = computed(() => {
  const i = chosen.value?.side.short === 'L' ? 0 : 1
  return !!chosen.value && props.trial.lost[i] && !serialConflict.value
    && ['interrupted', 'recording', 'paused'].includes(props.trial.phase)
    && recoveryStep(i) === '恢复' && props.feet[i]?.check?.ticket === chosen.value.check?.ticket
})

async function recover() {
  const foot = chosen.value
  if (!foot?.check?.receipt || !canRestore.value || pending.value) return
  pending.value = true
  problem.value = ''
  try {
    await restoreFoot(props.trial.id, foot.side.short, foot.check.receipt, foot.check.ticket)
    restore.value?.close()
  } catch (e) {
    problem.value = errorMessage(e)
  } finally {
    pending.value = false
  }
}
const markers = ref<HTMLDialogElement>()
const events = shallowRef<TrialEvent[]>([])
const paused = computed(() => ['pausing', 'paused'].includes(props.trial.phase))

watchEffect(() => {
  if (live.value && props.trial.closeBlocked && props.trial.phase !== 'finalizing') {
    if (!confirm.value?.open) confirm.value?.showModal()
  } else confirm.value?.close()
  if (!live.value) markers.value?.close()
  if (!canRestore.value) restore.value?.close()
})

async function showMarkers() {
  try {
    events.value = await trialEvents(props.trial.id)
    if (!markers.value?.open && live.value) markers.value?.showModal()
  } catch (e) {
    problem.value = errorMessage(e)
  }
}

async function act(step: Control | 'show') {
  if (pending.value) return
  pending.value = true
  problem.value = ''
  try {
    if (step === 'show') await showTrial(props.trial.id)
    else await trialControl(props.trial.id, step)
  } catch (e) {
    problem.value = errorMessage(e)
  } finally {
    pending.value = false
  }
}
</script>

<template>
  <section aria-label="试次状态" class="trial" :class="{ live }">
    <div class="row">
      <div>
        <h3>{{ trial.draft.subject }} · {{ trial.draft.activity }} · 试次 {{ trial.draft.number }}</h3>
        <p class="hint">{{ scopeName(trial.draft.side) }} ·
          {{ trial.draft.rawOnly ? '仅原始数据' : '含校准参考' }} ·
          第 {{ trial.segment }} 段 · 有效 {{ (trial.activeMs / 1000).toFixed(2) }} s / 总计 {{ (trial.elapsedMs / 1000).toFixed(2) }} s</p>
        <p class="hint">已接收 {{ received }} 帧 · 已接纳 {{ trial.accepted }} 帧 · 已提交 {{ trial.committed }} 帧
          <template v-if="trial.lastMarkMs !== null"> · 最近标记 {{ (trial.lastMarkMs / 1000).toFixed(3) }} s</template>
        </p>
        <p class="inline hint">
          <span v-for="(name, i) in ['左脚', '右脚']" :key="name" :class="i ? 'right' : 'left'">
            <template v-if="trial.draft.inputs[i]">{{ name }} {{ trial.writtenCounts[i] }} / {{ trial.sideCounts[i] }}
              · {{ (trial.footMs[i]! / 1000).toFixed(2) }} s {{ trial.lost[i] ? '· 中断' : '' }}</template>
          </span>
          已提交 / 接纳
        </p>
      </div>
      <div class="inline">
        <span role="status" aria-label="保存状态" :class="trial.phase">
          {{ trial.phase === 'starting' ? '等待所选脚首帧写入' : trial.phase === 'recording'
            ? trial.lost.some(Boolean) ? '单侧保存中' : '自动保存中' : phaseName[trial.phase] }}
        </span>
        <template v-if="live">
          <button class="primary" :disabled="pending || trial.phase !== 'recording'" @click="act('mark')"><Flag />标记</button>
          <button v-if="trial.markCount" class="link" :disabled="trial.phase === 'finalizing'" @click="showMarkers">{{ trial.markCount }} 条 · 补备注</button>
          <button v-if="paused" class="secondary" :disabled="pending || trial.phase !== 'paused'" @click="act('resume')"><Play />继续</button>
          <button v-else class="secondary" :disabled="pending || trial.phase !== 'recording'" @click="act('pause')"><Pause />暂停</button>
          <button class="secondary" :disabled="pending || trial.phase === 'finalizing'" @click="act('stop')">
            <CircleStop />{{ trial.phase === 'finalizing' ? '正在核对' : '结束并保存' }}
          </button>
        </template>
        <template v-else>
          <button v-if="trial.committed" class="link" :disabled="pending" @click="act('show')"><FolderOpen />打开位置</button>
          <button v-if="trial.committed" class="secondary" @click="$emit('review')">查看记录</button>
          <ExportDialog v-if="trial.committed" :key="trial.id" :id="trial.id" :number="trial.draft.number"
            :count="trial.committed" :incomplete="trial.phase !== 'completed'" />
          <button class="secondary" @click="$emit('repeat')"><RotateCcw />{{ trial.committed ? '再采一次' : '重新填写' }}</button>
        </template>
      </div>
    </div>
    <p v-if="overloaded || (!live && queued)" class="warning" role="status">
      {{ live ? '写入积压 · 已降低预览负担' : '存在未确认尾部' }} · 待提交 {{ queued }} 帧 · 最早待写 {{ trial.pendingMs }} ms · 可信至第 {{ trial.committed }} 帧
    </p>
    <template v-for="(cause, i) in trial.causes" :key="i">
      <div v-if="cause" class="inline warning">
        {{ i ? '右脚' : '左脚' }}{{ causeName[cause] }} · 末次接收 {{ trial.lastRx[i] ? localTime(trial.lastRx[i]!) : '未知' }} · 缺失帧数未知
        <template v-if="!serialConflict && trial.lost[i] && ['interrupted', 'recording', 'paused'].includes(trial.phase)">
          <button v-if="recoveryStep(i) === '恢复'"
            class="link" :disabled="pending" @click="chosen = feet[i]; problem = ''; restore?.showModal()">恢复{{ i ? '右脚' : '左脚' }}</button>
          <button v-else class="link" @click="$emit('devices')">{{ recoveryStep(i) }} · {{ i ? '右脚' : '左脚' }}</button>
        </template>
      </div>
    </template>
    <dialog ref="restore" aria-labelledby="restore-foot" @cancel="pending && $event.preventDefault()">
      <h2 id="restore-foot">恢复{{ chosen?.side.short === 'L' ? '左脚' : '右脚' }}录制</h2>
      <p>请确认仍是原鞋垫，已重新核验六点{{ trial.draft.rawOnly ? '' : '并完成归零与静止校准' }}。中断期间不会补入预览数据。</p>
      <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
      <footer>
        <button class="secondary" :disabled="pending" @click="restore?.close()">取消</button>
        <button class="primary" :disabled="pending || !canRestore" @click="recover">确认原鞋垫并恢复</button>
      </footer>
    </dialog>
    <p v-if="paused" class="warning">暂停中 · 仅预览，继续后开始新一段。</p>
    <dialog ref="markers" aria-labelledby="live-markers">
      <header class="row">
        <h2 id="live-markers">事件与标记</h2>
        <button class="icon-button" aria-label="关闭事件" @click="markers?.close()"><X /></button>
      </header>
      <TrialEvents :id="trial.id" :events="events" :duration-ms="trial.elapsedMs" live @saved="showMarkers" />
    </dialog>
    <dialog ref="confirm" aria-labelledby="close-trial" @cancel.prevent="act('keepOpen')">
      <h2 id="close-trial">当前试次还未结束</h2>
      <p>试次 {{ trial.draft.number }} · 已提交 {{ trial.committed }} 帧。结束后将先核对保存结果。</p>
      <p v-if="problem" class="warning">{{ problem }}</p>
      <footer>
        <button class="secondary" :disabled="pending" @click="act('keepOpen')">{{ trial.phase === 'interrupted' ? '保留试次' : paused ? '保持暂停' : '继续采集' }}</button>
        <button class="primary" :disabled="pending" @click="act('finishForClose')">结束保存并退出</button>
      </footer>
    </dialog>
    <p v-if="serialConflict" class="warning" role="alert">
      来源冲突，核验已锁定。保留当前试次，待鞋垫供电稳定后断开并重连原串口。
      逐脚重新核验{{ trial.draft.rawOnly ? '' : '、归零并完成静止校准' }}，再确认恢复。中断期间不补写。
      <button class="link" @click="$emit('devices')">前往串口</button>
    </p>
    <p v-if="problem || (trial.message && !serialConflict)" class="warning" role="alert">{{ problem || trial.message }}</p>
    <p v-if="trial.path && !live" class="hint">{{ trial.path }}</p>
  </section>
</template>

<style scoped>
.trial { padding: .85rem 1rem; background: var(--sidebar); border-radius: 12px; margin-block: .8rem .2rem; overflow-wrap: anywhere; }
.live { position: sticky; top: 0; z-index: 4; box-shadow: 0 2px 0 var(--line); font-variant-numeric: tabular-nums; }
dialog { max-width: min(56rem, 90vw); }
dialog > p { margin-top: .8rem; }
.row, .inline { flex-wrap: wrap; }
h3 { margin-bottom: .3rem; }
[role=status] { font-size: .92rem; font-weight: 600; color: var(--accent); }
[role=status].completed { color: var(--right); }
[role=status].interrupted, [role=status].failed, [role=status].incomplete { color: var(--warning); }
</style>
