<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { RefreshCw, SquareTerminal } from '@lucide/vue'
import { errorMessage } from '../native'
import {
  bits, configText, flow, listPorts, parity, serialDefaults, serialAction, stop,
  type Config, type Port, type SerialAction, type SerialStatus,
} from '../serial'
import RawPreview from './RawPreview.vue'
import SerialReadings from './SerialReadings.vue'
import SerialRate from './SerialRate.vue'

const props = defineProps<{ status: SerialStatus | null | undefined; recording: boolean }>()
const ports = ref<Port[]>([])
const name = ref('')
const choice = computed(() => ports.value.find((p) => p.name === name.value))
const config = ref<Config>({ ...serialDefaults })
const refreshing = ref(false)
const pending = ref(false)
const problem = ref('')
const locked = computed(() => ['opening', 'connected', 'closing'].includes(props.status?.phase ?? ''))
const phases = {
  opening: '正在打开串口…', connected: '串口已打开',
  closing: '正在释放端口…', disconnected: '串口已断开', failed: '串口连接失败',
}
const invalidBaud = computed(() => {
  const { baudRate } = config.value
  return !Number.isInteger(baudRate) || baudRate < 1 || baudRate > 0xffffffff
})
const invalidBits = computed(() => config.value.dataBits === 'Five' && config.value.stopBits === 'Two')
const invalid = computed(() => {
  if (invalidBaud.value) return '波特率须为驱动支持的正整数。'
  if (invalidBits.value) return '5 个数据位不能搭配 2 个停止位。'
  return ''
})

watch(() => props.status?.epoch, () => {
  if (props.status && locked.value) {
    name.value = props.status.port.name
    config.value = { ...props.status.requested }
  }
}, { immediate: true })

async function refresh() {
  if (refreshing.value) return
  refreshing.value = true
  problem.value = ''
  const before = choice.value
  try {
    const next = await listPorts()
    ports.value = next
    if (name.value && (!choice.value || (before && before.description !== choice.value.description))) {
      name.value = ''
      problem.value = '端口或设备已变更，请重新选择。'
    }
  } catch (error) {
    ports.value = []
    name.value = ''
    problem.value = errorMessage(error)
  } finally {
    refreshing.value = false
  }
}

async function perform(action: SerialAction) {
  if (pending.value) return
  pending.value = true
  problem.value = ''
  try {
    await serialAction(action)
  } catch (error) {
    problem.value = errorMessage(error)
  } finally {
    pending.value = false
  }
}

function connect() {
  if (!locked.value && !refreshing.value && choice.value && !invalid.value) {
    void perform({ type: 'connect', port: choice.value, config: config.value })
  }
}
function togglePreview(visible: boolean) {
  if (props.status) void perform({ type: 'preview', epoch: props.status.epoch, visible })
}

onMounted(refresh)
</script>

<template>
  <section class="serial" aria-labelledby="serial-title">
    <div class="row">
      <h2 id="serial-title">串口接收器</h2>
      <button class="secondary" :disabled="refreshing" @click="refresh">
        <RefreshCw aria-hidden="true" />刷新端口
      </button>
    </div>
    <form id="serial-connect" novalidate @submit.prevent="connect">
      <fieldset :disabled="locked || pending">
        <label class="endpoint">串口
          <select v-model="name" :disabled="refreshing || !ports.length" @change="problem = ''">
            <option disabled value="">{{ refreshing ? '刷新中…' : ports.length ? '选择接收器端口' : '未发现串口' }}</option>
            <option v-for="port in ports" :key="port.name" :value="port.name">
              {{ port.name }} · {{ port.description }}
            </option>
          </select>
        </label>
        <label>波特率 (bit/s)
          <input v-model.number="config.baudRate" type="number" min="1" max="4294967295" step="1"
            :aria-invalid="invalidBaud" required />
        </label>
        <label>数据位<select v-model="config.dataBits" :aria-invalid="invalidBits">
          <option v-for="(value, id) in bits" :key="id" :value="id">{{ value }}</option>
        </select></label>
        <label>校验<select v-model="config.parity">
          <option v-for="(value, id) in parity" :key="id" :value="id">{{ value }}</option>
        </select></label>
        <label>停止位<select v-model="config.stopBits" :aria-invalid="invalidBits">
          <option v-for="(value, id) in stop" :key="id" :value="id">{{ value }}</option>
        </select></label>
        <label>流控<select v-model="config.flowControl">
          <option v-for="(value, id) in flow" :key="id" :value="id">{{ value }}</option>
        </select></label>
      </fieldset>
    </form>
    <div class="row actions">
      <SerialRate :status="status" :pending="pending" :locked="recording" @send="perform" />
      <button v-if="locked && status" type="button" class="secondary"
        :disabled="pending || status.phase === 'closing'"
        @click="perform({ type: 'disconnect', epoch: status.epoch })">
        {{ status.phase === 'opening' ? '取消连接' : '断开串口' }}
      </button>
      <button v-else class="primary" type="submit" form="serial-connect"
        :disabled="!choice || !!invalid || refreshing || pending || status === undefined">
        {{ status && status.port.name === name ? '重新连接' : '连接串口' }}
      </button>
    </div>
    <p v-if="invalid || problem || (status?.error && name === status.port.name)" role="alert" class="warning">
      {{ invalid || problem || status?.error?.message }}
    </p>
    <div v-if="status && (locked || status.port.name === name)" class="connection">
      <p role="status">{{ status.port.name }} · {{ phases[status.phase] }} · 连接代次 {{ status.epoch.slice(0, 8) }}</p>
      <template v-if="status.phase === 'connected' && status.actual">
        <p class="hint">驱动读回 {{ configText(status.actual) }}</p>
        <p v-if="configText(status.actual) !== configText(status.requested)" class="warning">
          驱动参数与设置不符，请核对。
        </p>
      </template>
    </div>
    <SerialReadings v-if="status?.phase === 'connected' && status.readings" :summary="status.readings" />
    <RawPreview v-if="status?.phase === 'connected' && status.preview" :key="status.epoch"
      :source="status.port.name" :epoch="status.epoch" :data="status.preview" @visibility="togglePreview" />
    <div v-else-if="!locked" class="preview-empty row">
      <h3 class="inline"><SquareTerminal aria-hidden="true" />原始字节预览</h3>
    </div>
  </section>
</template>

<style scoped>
.serial { padding-block: var(--gap); }
fieldset {
  display: grid;
  grid-template-columns: minmax(12rem, 2.4fr) minmax(8.5rem, 1.2fr) .75fr 1fr .85fr 1.1fr;
  gap: 12px;
  border: none;
  margin: 18px 0;
  padding: 0;
  min-width: 0;
}
label { display: grid; gap: 8px; min-width: 0; color: var(--muted); font-size: .9rem; }
.actions { flex-wrap: wrap; gap: 12px; }
.connection { display: grid; gap: 8px; margin-top: 16px; }
.preview-empty { margin-top: 1.25rem; flex-wrap: wrap; border-top: 1px solid var(--line); padding-top: 1.25rem; }
.preview-empty .lucide { color: var(--muted); }
@media (max-width: 1150px) {
  fieldset { grid-template-columns: repeat(4, minmax(0, 1fr)); }
  .endpoint { grid-column: span 3; }
}
</style>
