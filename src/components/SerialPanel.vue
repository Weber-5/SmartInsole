<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { RefreshCw } from '@lucide/vue'
import { preferences } from '../preferences'
import { errorMessage } from '../native'
import {
  bits, configText, flow, isSampling, listPorts, parity, preset, serialAction, stop,
  type Config, type Port, type SerialAction, type SerialStatus,
} from '../serial'
import RawPreview from './RawPreview.vue'
import SerialInspector from './SerialInspector.vue'
import SerialReadings from './SerialReadings.vue'
import SerialRate from './SerialRate.vue'
import SerialSample from './SerialSample.vue'

const props = defineProps<{ status: SerialStatus | null | undefined; directory: string; recording: boolean }>()
const sampling = computed(() => isSampling(props.status))
const ports = ref<Port[]>([])
const name = ref(preferences.value.port?.name ?? '')
const choice = computed(() => ports.value.find((p) => p.name === name.value))
const config = ref<Config>({ ...preferences.value.serial })
watch(preferences, (value) => {
  if (locked.value) return
  name.value = value.port?.name ?? ''
  config.value = { ...value.serial }
})
const refreshing = ref(false)
const pending = ref(false)
const problem = ref('')
const locked = computed(() => ['opening', 'connected', 'closing'].includes(props.status?.phase ?? ''))
const phases = {
  opening: '正在打开串口…', connected: '串口已打开',
  closing: '正在等待驱动释放端口…', disconnected: '串口已断开', failed: '串口连接失败',
}
const invalidBaud = computed(() => {
  const { baudRate } = config.value
  return !Number.isInteger(baudRate) || baudRate < 1 || baudRate > 0xffffffff
})
const invalidBits = computed(() => config.value.dataBits === 'Five' && config.value.stopBits === 'Two')
const invalid = computed(() => {
  if (invalidBaud.value) return '波特率须为正整数，请核对驱动支持的范围。'
  if (invalidBits.value) return '5 个数据位不能使用 2 个停止位。'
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
    const preferred = preferences.value.port
    if (name.value && (!choice.value || (before && before.description !== choice.value.description)
      || (preferred?.name === name.value && preferred.description !== choice.value.description))) {
      name.value = ''
      problem.value = '原串口已移除或设备信息有变化，请核对后重新选择。'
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
      <div class="inline">
        <SerialInspector />
        <button class="secondary" :disabled="refreshing" @click="refresh">
          <RefreshCw aria-hidden="true" />刷新端口
        </button>
      </div>
    </div>
    <form novalidate @submit.prevent="connect">
      <fieldset :disabled="locked || pending">
        <label class="endpoint">串口
          <select v-model="name" :disabled="refreshing || !ports.length" @change="problem = ''">
            <option disabled value="">{{ refreshing ? '正在刷新…' : ports.length ? '请选择端口' : '未发现串口' }}</option>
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
      <div class="row actions">
        <p role="status" aria-label="串口列表状态" class="hint">
          <template v-if="refreshing">正在读取系统串口…</template>
          <template v-else-if="!ports.length">未发现串口，请插入接收器并检查驱动后刷新。</template>
          <template v-else>已发现 {{ ports.length }} 个端口，请按实物确认接收器。</template>
        </p>
        <div class="inline">
          <button type="button" class="link" :disabled="locked || pending" @click="config = { ...preset }">
            恢复 4.0 预设
          </button>
          <button v-if="locked && status" type="button" class="secondary"
            :disabled="pending || sampling || status.phase === 'closing'"
            @click="perform({ type: 'disconnect', epoch: status.epoch })">
            {{ status.phase === 'opening' ? '取消连接' : '断开串口' }}
          </button>
          <button v-else class="primary" type="submit"
            :disabled="!choice || !!invalid || refreshing || pending || status === undefined">
            {{ status && status.port.name === name ? '重新连接' : '连接串口' }}
          </button>
        </div>
      </div>
      <p v-if="invalid || problem || (status?.error && name === status.port.name)" role="alert" class="warning">
        {{ invalid || problem || status?.error?.message }}
      </p>
    </form>
    <div v-if="status && (locked || status.port.name === name)" class="connection">
      <p role="status">{{ status.port.name }} · {{ phases[status.phase] }} · 连接代次 {{ status.epoch.slice(0, 8) }}</p>
      <template v-if="status.phase === 'connected' && status.actual">
        <p class="hint">驱动读回 {{ configText(status.actual) }}</p>
        <p v-if="configText(status.actual) !== configText(status.requested)" class="warning">
          驱动接受的配置与请求不同，请核对后再使用。
        </p>
      </template>
    </div>
    <SerialRate :status="status" :pending="pending" :locked="sampling || recording" @send="perform" />
    <p v-if="recording && !sampling" class="hint">试次期间不能另开留样。如需单独保留原文，请先结束并保存试次，再在断开前选择「准备留样 → 排查原文」。</p>
    <SerialSample v-else :status="status" :pending="pending" :directory="directory" @send="perform" />
    <SerialReadings v-if="status?.phase === 'connected' && status.readings" :summary="status.readings" />
    <RawPreview v-if="status?.phase === 'connected' && status.preview" :key="status.epoch"
      :source="status.port.name" :epoch="status.epoch" :data="status.preview" @visibility="togglePreview" />
    <div v-else-if="!locked" class="preview-empty">
      <h3>原始字节预览</h3>
      <p class="hint">RF-BM-2642 · 先连接主机，再给鞋垫上电。连接后约 4 秒开始发送带 L / R 的数据。</p>
      <p class="hint">可在此检查六路电压、六轴 IMU 和电池电压。诊断不创建试次。</p>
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
.connection { display: grid; gap: 8px; margin-top: 16px; }
.preview-empty { margin-top: 20px; border-top: 1px solid var(--line); padding-top: 18px; }
.preview-empty p { margin-top: 8px; }
@media (max-width: 1150px) {
  fieldset { grid-template-columns: repeat(4, minmax(0, 1fr)); }
  .endpoint { grid-column: span 3; }
}
</style>
