<script setup lang="ts">
import { computed } from 'vue'
import { Check, FolderOpen } from '@lucide/vue'
import { sides } from '../native'
import { formatReading as format, localTime } from '../preview'
import { footStatus } from '../binding'
import { useFootCommand } from '../footCommand'
import type { SerialStatus } from '../serial'
import type { Overview, Transport } from '../ble'
import SerialReadings from './SerialReadings.vue'

const props = defineProps<{
  serial: SerialStatus | null | undefined
  ble: Overview | undefined
  transport: Transport
  readonly?: boolean
}>()
const { send, verify, pending, problem } = useFootCommand(() => !!props.readonly)
const bluetooth = computed(() => props.transport === 'ble')
const serialConflict = computed(() => !bluetooth.value && props.serial?.phase === 'connected'
  && props.serial.readings?.conflict ? props.serial.readings : undefined)
const feet = computed(() => serialConflict.value ? [] : sides.map((side) => bluetooth.value
  ? footStatus(side, null, props.ble?.links) : footStatus(side, props.serial)))
const dual = computed(() => bluetooth.value ? props.ble?.dualReady
  : props.serial?.phase === 'connected' && props.serial.readings?.dualReady)
const state = computed(() => {
  if (serialConflict.value) return '来源冲突 · 核验已锁定'
  if (dual.value) return '双脚已核验'
  const live = feet.value.filter((f) => f.reading?.latest)
  if (live.length === 1) return '仅收到' + live[0]!.side.label + '有效帧 · 双脚未就绪'
  return '双脚未就绪'
})

</script>

<template>
  <section class="checks" aria-label="双足通道状态">
    <div class="row">
      <strong>{{ bluetooth ? '蓝牙' : '串口' }} · {{ state }}</strong>
      <button v-if="!readonly" class="link" :disabled="pending" @click="send({ type: 'showDirectory' })">
        <FolderOpen aria-hidden="true" />打开核验目录
      </button>
    </div>
    <p v-if="bluetooth && ble?.links.some((l) => l.phase === 'subscribed' && !l.side)" class="warning">
      存在未选足侧的订阅，请在蓝牙设备下按实物选择左右脚。
    </p>
    <p v-if="!readonly && !serialConflict" class="hint">
      先右后左，空载开始。从鞋尖到鞋跟逐点按压，确认对应电压明显下降再点击，松开后继续。
      按右脚 P6 时请核对左脚没有同步下降。
    </p>
    <SerialReadings v-if="serialConflict" :summary="serialConflict" />
    <p v-else-if="!bluetooth && serial?.readings?.lastError" class="warning">最近异常 · {{ serial.readings.lastError }}</p>
    <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
    <section v-for="f in feet" :key="f.side.id" class="foot" :aria-label="f.side.label + '通道'">
      <header class="row">
        <div class="inline">
          <span class="side-badge" :class="f.side.id">{{ f.side.short }}</span>
          <h3>{{ f.side.label }}</h3>
          <strong :class="f.check?.verified ? f.side.id : 'muted'">{{ f.status }}</strong>
        </div>
        <div v-if="!readonly" class="inline">
          <span v-if="f.sampling" class="hint">请先完成诊断留样</span>
          <template v-if="f.check?.dropV">
            <button class="link" :disabled="pending || f.sampling" @click="verify(f, { type: 'reset' })">
              {{ f.check.verified ? '解除核验' : '取消核验' }}
            </button>
            <button v-if="!f.check.verified" class="primary"
              :disabled="pending || f.sampling || f.check.order.length !== 6"
              @click="verify(f, { type: 'confirm' })">确认{{ f.side.label }}并保存</button>
          </template>
          <button v-else class="secondary" :disabled="!f.reading?.latest || pending || f.sampling"
            @click="verify(f, { type: 'begin' })">{{ f.side.label }}空载开始核验</button>
        </div>
      </header>
      <p v-if="f.epoch" class="hint source">
        {{ f.source }} · 代次 {{ f.epoch.slice(0, 8) }}
        <template v-if="f.link?.subscription"> · 订阅 {{ f.link.subscription.slice(0, 8) }}</template>
        <template v-if="f.reading">
          · {{ f.reading.wireLabel }} 报文 · {{ f.reading.count }} 帧
          · 接收 {{ f.reading.frequencyHz == null ? '—' : format(f.reading.frequencyHz, 1) + ' Hz' }}
          · 最后有效 {{ f.reading.lastRxMs ? localTime(f.reading.lastRxMs) : '—' }}
        </template>
      </p>
      <p v-if="f.link && f.conflict" class="warning">{{ f.conflict }}</p>
      <p v-else-if="f.link?.readings?.lastError" class="warning">最近异常 · {{ f.link.readings.lastError }}</p>
      <div class="points">
        <button v-for="n in 6" :key="n" :aria-label="f.side.label + ' P' + n"
          :aria-pressed="f.check?.order.includes(n) ?? false"
          :disabled="readonly || !f.check?.dropV || f.check.verified || f.check.order.includes(n)
            || pending || f.sampling || !f.check.dropV[n - 1]"
          @click="verify(f, { type: 'point', channel: n })">
          <strong :class="f.side.id"><Check v-if="f.check?.order.includes(n)" aria-hidden="true" />P{{ n }}</strong>
          <span>{{ f.reading?.latest ? format(f.reading.latest.fsrV[n - 1]) + ' V' : '—' }}</span>
          <span v-if="f.check?.dropV" class="hint">↓ {{ format(f.check.dropV[n - 1], 3) }} V</span>
        </button>
      </div>
      <p v-if="f.reading?.latest" class="hint">
        加速度 XYZ (g) {{ f.reading.latest.accelerationG.map((v) => format(v, 3)).join(' / ') }}
        · 角速度 XYZ (°/s) {{ f.reading.latest.gyroDps.map((v) => format(v, 3)).join(' / ') }}
        · 电池 {{ format(f.reading.latest.batteryV, 2) }} V
      </p>
      <p v-if="f.reading?.unchanged.length" class="warning">
        P{{ f.reading.unchanged.join('、P') }} 已有 5 秒读数未变，请按压核对。
      </p>
      <p v-if="f.check?.dropV" class="hint">
        已核对 {{ f.check.order.length }} / 6
        <template v-if="f.check.order.length"> · P{{ f.check.order.join(' → P') }}</template>
        <template v-if="f.check.receipt"> · 已保存 T06-{{ f.check.receipt }}.json</template>
      </p>
    </section>
    <p v-if="!serialConflict" class="hint">P1–P6 对应 FSR0–5。↓ 为本步相对空载的最大压降，点击后保留该点的值。</p>
    <p class="hint">两脚需使用同一种连接方式。断流、重连或换绑后请重新核验。此处不创建正式试次。</p>
  </section>
</template>

<style scoped>
.checks { container-type: inline-size; font-variant-numeric: tabular-nums; padding-block: 10px; }
.foot { padding-block: 12px; margin-top: 8px; border-top: 1px solid var(--line); }
.foot p { margin-top: 5px; overflow-wrap: anywhere; }
.row, .inline { flex-wrap: wrap; }
.points { display: grid; grid-template-columns: repeat(6, minmax(0, 1fr)); gap: 8px; margin-block: 9px; }
.points button { flex-direction: column; padding: 8px 2px; gap: 3px; border-color: var(--line); font-size: .91rem; }
.points strong { display: flex; align-items: center; gap: 4px; }
.points button:disabled { opacity: 1; background: var(--soft); border-color: transparent; }
.points button:enabled { border-color: var(--accent); }
.points button[aria-pressed=true] { background: var(--tint); }
.points button:enabled:hover { background: var(--tint); }
@container (width < 720px) {
  .points { grid-template-columns: repeat(3, minmax(0, 1fr)); }
}
</style>
