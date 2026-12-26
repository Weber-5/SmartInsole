<script setup lang="ts">
import { computed } from 'vue'
import { Activity, Scale, FolderOpen } from '@lucide/vue'
import { sides } from '../native'
import { calibrating, footStatus, type CalibrationStatus } from '../binding'
import { useFootCommand } from '../footCommand'
import { formatReading, localTime } from '../preview'
import type { SerialStatus } from '../serial'
import type { Overview, Transport } from '../ble'

const props = defineProps<{
  serial: SerialStatus | null | undefined
  ble: Overview | undefined
  transport: Transport
}>()
const { verify, pending, problem, send } = useFootCommand()
const tasks = [
  { kind: 'pressure', title: '压力归零', icon: Scale, tip: '移开双脚，保持鞋垫空载。' },
  { kind: 'imu', title: 'IMU 校准', icon: Activity, tip: '先平放再开始，校准期间请勿触碰。检测到晃动后需静止重试。' },
] as const
const feet = computed(() => sides.map((side) => {
  const foot = props.transport === 'ble' ? footStatus(side, null, props.ble?.links) : footStatus(side, props.serial)
  const profile = foot.check?.calibration
  return {
    foot, side, profile, disabled: !foot.check?.verified || !foot.reading?.latest || foot.sampling || calibrating(profile),
    actions: tasks.map((task) => ({ ...task, status: profile?.[task.kind] })),
  }
}))
const labels = { idle: '未校准', running: '校准中', saving: '保存中', ready: '已校准', failed: '校准失败' }
function summary(status?: CalibrationStatus) {
  if (!status || status.state === 'idle') return labels.idle
  return labels[status.state] + ' · ' + localTime(status.at)
}
function vector(numbers: number[]) {
  return numbers.map((n) => formatReading(n, 4)).join(' / ')
}
</script>

<template>
  <div class="row intro">
    <p class="hint">先完成本脚六点核验，再逐项校准。每项需连续静止至少 2 秒。</p>
    <button class="link" :disabled="pending" @click="send({ type: 'showDirectory' })">
      <FolderOpen aria-hidden="true" />打开校准目录
    </button>
  </div>
  <p v-if="problem" class="warning" role="alert">{{ problem }}</p>
  <div class="feet">
    <section v-for="{ foot, side, profile, actions, disabled } in feet" :key="side.id" :aria-label="side.label + '校准'">
      <header class="inline">
        <span class="side-badge" :class="side.id">{{ side.short }}</span>
        <h3>{{ side.label }}</h3>
        <span class="hint">{{ foot.status }}</span>
      </header>
      <p class="hint source" v-if="foot.epoch">
        {{ foot.source }} · 代次 {{ foot.epoch.slice(0, 8) }}
        <template v-if="foot.link?.subscription"> · 订阅 {{ foot.link.subscription.slice(0, 8) }}</template>
      </p>
      <p class="warning" v-if="foot.conflict">{{ foot.conflict }}</p>
      <p class="hint" v-else-if="foot.sampling">请先完成诊断留样。</p>
      <div class="task" v-for="{ kind, title, icon, tip, status } in actions" :key="kind">
        <div class="row">
          <span class="inline"><component :is="icon" aria-hidden="true" />{{ title }}</span>
          <button class="secondary" :aria-label="side.label + title" :disabled="disabled || pending"
            @click="verify(foot, { type: 'calibrate', kind })">
            {{ status?.state === 'failed' ? '重试' : status?.state === 'ready' ? '重新校准' : '开始' }}
          </button>
        </div>
        <p class="hint">{{ tip }}</p>
        <strong class="result" :class="status?.state" role="status">{{ summary(status) }}</strong>
        <p v-if="status?.state === 'failed'" class="warning">{{ status.message }}</p>
        <template v-if="status?.state === 'ready'">
          <div v-if="status.values.kind === 'pressure'" class="channels" aria-label="空载基线">
            <span v-for="(v, i) in status.values.baselineV" :key="i">
              <b>P{{ i + 1 }}</b> {{ formatReading(v, 4) }} V
            </span>
          </div>
          <template v-else>
            <p class="hint">角速度偏置 XYZ (°/s)　{{ vector(status.values.gyroBiasDps) }}</p>
            <p class="hint">重力方向 XYZ　{{ vector(status.values.gravityDirection) }}</p>
            <p class="hint">校准期间加速度极差 XYZ (g)　{{ vector(status.values.accelerationSpanG) }}</p>
            <p class="hint">角速度极差 XYZ (°/s)　{{ vector(status.values.gyroSpanDps) }}</p>
          </template>
          <p class="hint">版本 {{ status.id.slice(0, 8) }} · {{ status.frames }} 帧 · {{ status.durationMs }} ms</p>
        </template>
      </div>
      <button v-if="profile && [profile.imu, profile.pressure].some((s) => s.state === 'ready')" class="link"
        :disabled="pending || disabled" @click="verify(foot, { type: 'invalidateCalibration' })">
        {{ side.label }}已移位，停用本脚校准
      </button>
    </section>
  </div>
  <p class="hint note">仅对当前绑定生效。断开、换绑或移位后请重新核对。保留原始读数，尚未做物理负载标定。</p>
</template>

<style scoped>
.intro { margin-block: .6rem; flex-wrap: wrap; }
.feet { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 1rem; }
section { border: 1px solid var(--line); border-radius: 14px; padding: 1rem; min-width: 0; }
.source, .note { margin-top: .65rem; overflow-wrap: anywhere; }
.task { border-top: 1px solid var(--line); margin-top: .9rem; padding-top: .65rem; }
.task .row { font-weight: 600; margin-bottom: 5px; }
.result { display: block; font-size: .9rem; margin-top: .35rem; color: var(--muted); }
.ready { color: var(--right); }
.running, .saving { color: var(--accent); }
.failed { color: var(--warning); }
.channels { display: grid; grid-template-columns: repeat(3, 1fr); gap: 5px; margin: .6rem 0; }
.channels span { padding: .35rem; border-radius: 7px; background: var(--sidebar); font-size: .88rem; font-variant-numeric: tabular-nums; }
.channels b { color: var(--muted); display: block; }
section .link { margin-top: .65rem; font-size: .9rem; }
</style>
