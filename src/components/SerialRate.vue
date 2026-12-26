<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { SerialAction, SerialStatus } from '../serial'

const props = defineProps<{ status: SerialStatus | null | undefined; pending: boolean; locked?: boolean }>()
const emit = defineEmits<{ send: [action: SerialAction] }>()
const conflict = computed(() => props.status?.readings?.conflict)
const rate = computed(() => conflict.value ? null : props.status?.rate)
const target = computed(() => rate.value?.target)
const label = computed(() => target.value === 'L' ? '左脚' : target.value === 'R' ? '右脚' : '未确认')
const expected = ref<number | ''>(100)
const isolated = ref(false)
const dialog = ref<HTMLDialogElement>()
const eligible = computed(() => !props.locked && props.status?.phase === 'connected' && !!target.value &&
  ['available', 'confirmed', 'accepted', 'rejected'].includes(rate.value?.state ?? ''))
const valid = computed(() => typeof expected.value === 'number' && Number.isInteger(expected.value)
  && expected.value >= 1 && expected.value <= 100)
const canQuery = computed(() => isolated.value && eligible.value && !props.pending)
const canSet = computed(() => canQuery.value && valid.value && !!rate.value?.ticket)
const measured = computed(() => target.value
  ? props.status?.readings?.sides[target.value === 'L' ? 0 : 1].frequencyHz : null)
const hints = {
  waiting: '等待单只鞋垫连续发送带足侧的有效行。',
  available: '左脚对应 R 报文，右脚对应 L 报文。请先核对调频目标与实物，再查询设备。',
  querying: '已发送查询，正在等待设备回复…',
  confirmed: '设备已回复。查询后 30 秒内可写入一次，超时请重新查询。',
  setting: '等待写入回执，不要切换鞋垫或断电。',
  accepted: '设备已确认写入。可再次查询核对，断电重启后再复核保持情况。',
  rejected: '设备拒绝了命令。核对参数，确认单脚供电后重新查询。',
  conflict: '本次串口已出现两种足侧，禁止调频。只给目标鞋垫供电，重新连接串口。',
  timeout: '回复超时，设备状态未知。请重新连接串口后查询。',
  mismatch: '命令和回复无法对应。请只保留目标鞋垫并重新连接串口。',
  stale: '来源尚未稳定。请等待同侧连续有效行。',
  wrongConfig: '驱动读回与 4.0 预设不一致。请断开后恢复预设再连接。',
}

watch([() => props.status?.epoch, target], () => { isolated.value = false })
watch(eligible, (yes) => {
  if (!yes && !['querying','setting'].includes(rate.value?.state ?? '')) isolated.value = false
})
watch(canSet, (yes) => { if (!yes) dialog.value?.close() })

function query() {
  if (canQuery.value && props.status && target.value) emit('send', {
    type: 'rate', epoch: props.status.epoch, request: { type: 'query', side: target.value, isolated: isolated.value },
  })
}
function write() {
  dialog.value?.close()
  if (canSet.value && props.status && target.value && rate.value?.ticket && typeof expected.value === 'number') {
    emit('send', {
      type: 'rate', epoch: props.status.epoch,
      request: { type: 'set', side: target.value, isolated: isolated.value, hz: expected.value, ticket: rate.value.ticket },
    })
    isolated.value = false
  }
}
</script>

<template>
  <details class="rate">
    <summary>逐脚采样率</summary>
    <p class="hint">主机只向最后连接的鞋垫转发命令。调频前请给另一只断电，并重新连接主机串口。设置会掉电保存。</p>
    <div class="values">
      <div>调频目标<strong>{{ label }}</strong></div>
      <div>设备确认值<strong>{{ rate?.confirmedHz === null || !rate ? '—' : rate.confirmedHz + ' Hz' }}</strong></div>
      <div>实际接收频率<strong>{{ measured == null ? '—' : measured.toFixed(1) + ' Hz' }}</strong></div>
      <label>期望采样率 (Hz)
        <input v-model.number="expected" type="number" min="1" max="100" step="1" :aria-invalid="!valid" />
      </label>
    </div>
    <p v-if="!valid" class="warning" role="alert">采样率须为 1–100 Hz 的整数。</p>
    <p role="status" aria-label="调频状态" class="hint">
      {{ locked ? '留样或试次期间不允许查询或调频。'
        : conflict ? '足侧来源不明，重连前已停用查询和调频。'
        : rate?.state === 'confirmed' && !rate.ticket ? '写入许可已失效。如需更改，请重新查询。'
        : rate ? hints[rate.state] : '连接主机后，先确认单脚有效数据。' }}
      <template v-if="rate?.requestedHz">上次请求写入 {{ rate.requestedHz }} Hz。</template>
    </p>
    <div class="row controls">
      <label class="inline"><input v-model="isolated" :disabled="!eligible" type="checkbox" />
        我已核对足侧，只有目标鞋垫供电</label>
      <div class="inline">
        <button class="secondary" :disabled="!canQuery" @click="query">查询采样率</button>
        <button class="primary" :disabled="!canSet" aria-haspopup="dialog" @click="dialog?.showModal()">设置采样率</button>
      </div>
    </div>
    <dialog ref="dialog" aria-labelledby="confirm-rate">
      <h2 id="confirm-rate">确认更改{{ label }}采样率？</h2>
      <p>将从 {{ rate?.confirmedHz }} Hz 改为 {{ expected }} Hz，立即生效，掉电后仍保留。请再次确认另一只鞋垫已断电。</p>
      <footer>
        <button class="secondary" autofocus @click="dialog?.close()">取消</button>
        <button class="primary" :disabled="!canSet" @click="write">确认写入</button>
      </footer>
    </dialog>
  </details>
</template>

<style scoped>
.rate { margin-top: 16px; padding-block: 14px; border-top: 1px solid var(--line); }
p { margin-block: 12px; line-height: 1.6; }
.values { display: grid; grid-template-columns: repeat(4, 1fr); align-items: start; gap: 12px; margin-block: 16px; color: var(--muted); font-size: .9rem; }
.values strong { display: block; font-size: 1.2rem; color: var(--ink); margin-top: 12px; }
.values input { margin-top: 6px; }
.controls { flex-wrap: wrap; }
.controls label { font-size: .92rem; }
.controls input { width: 1.1rem; height: 1.1rem; accent-color: var(--accent); }
dialog { width: min(92vw, 440px); }
</style>
