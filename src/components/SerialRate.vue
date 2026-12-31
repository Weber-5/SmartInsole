<script setup lang="ts">
import { computed, ref } from 'vue'
import type { SerialAction, SerialStatus } from '../serial'

const props = defineProps<{ status: SerialStatus | null | undefined; pending: boolean; locked: boolean }>()
const emit = defineEmits<{ send: [action: SerialAction] }>()
const expected = ref<number | ''>(100)
const rate = computed(() => props.status?.rate)
const valid = computed(() => typeof expected.value === 'number' && Number.isInteger(expected.value)
  && expected.value >= 1 && expected.value <= 100)
const canSend = computed(() => valid.value && !props.pending && !props.locked &&
  props.status?.phase === 'connected' && !props.status.readings?.conflict &&
  !!rate.value?.target && !!rate.value.ticket)
const label = computed(() => {
  const current = rate.value
  if (!current) return '发送'
  if (['querying', 'setting', 'confirmed'].includes(current.state)) return '发送中'
  if (current.requestedHz === expected.value) {
    if (current.state === 'accepted') return '已发送'
    if (['timeout', 'mismatch', 'rejected'].includes(current.state)) return '发送失败'
  }
  return '发送'
})
function submit() {
  const current = rate.value
  if (!canSend.value || !props.status || !current?.target || !current.ticket || typeof expected.value !== 'number') return
  emit('send', { type: 'rate', epoch: props.status.epoch,
    request: { side: current.target, hz: expected.value, ticket: current.ticket } })
}
</script>

<template>
  <form class="rate inline" @submit.prevent="submit">
    <label for="serial-frequency">采样频率</label>
    <div class="value inline">
      <input id="serial-frequency" v-model.number="expected" type="number" min="1" max="100" step="1"
        required :aria-invalid="!valid" aria-label="采样频率 (Hz)" />
      <span>Hz</span>
    </div>
    <button type="submit" class="secondary" :disabled="!canSend" aria-live="polite">{{ label }}</button>
  </form>
</template>

<style scoped>
.rate { flex-wrap: wrap; }
label, .value span { font-size: .9rem; color: var(--muted); }
.value { position: relative; }
.value input { width: 7.25rem; padding-right: 2.4rem; font-variant-numeric: tabular-nums; }
.value input[aria-invalid=true] { border-color: var(--warning); }
.value span { position: absolute; right: .7rem; pointer-events: none; }
</style>
