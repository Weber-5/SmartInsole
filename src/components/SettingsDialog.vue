<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { FolderOpen, Monitor, Moon, Sun, X } from '@lucide/vue'
import { errorMessage, saveSettings, type Settings, type Snapshot } from '../native'
import { defaults, settingsProblem } from '../preferences'
import { bits, configText, flow, listPorts, parity, stop, type Port, type SerialStatus } from '../serial'
import type { Overview } from '../ble'
import { chooseDefault } from '../trial'

const props = defineProps<{
  snapshot: Snapshot; recording: boolean; serial: SerialStatus | null | undefined; ble: Overview | undefined
}>()
const emit = defineEmits<{ saved: [settings: Settings] }>()
const options = [
  { value: 'light', name: '浅色', icon: Sun },
  { value: 'dark', name: '深色', icon: Moon },
  { value: 'system', name: '跟随系统', icon: Monitor },
] as const
const tabs = ['显示与外观', '连接与采集', '保存与导出', '操作帮助']
const tab = ref(0)
const dialog = ref<HTMLDialogElement>()
const draft = ref<Settings>({ appearance: 'system', experiment: defaults(), directory: null })
const prefs = computed(() => draft.value.experiment)
const invalid = computed(() => settingsProblem(prefs.value))
const pending = ref(false)
const problem = ref('')
const ports = ref<Port[]>([])
const token = ref<string | null>(null)
const space = ref<number>()
const division = computed({
  get: () => !prefs.value.division ? 'none' : 'minutes' in prefs.value.division ? 'minutes' : 'mib',
  set: (v: string) => { prefs.value.division = v === 'none' ? null : v === 'minutes' ? { minutes: 60 } : { mib: 512 } },
})
const readings = computed(() => prefs.value.transport === 'serial' ? props.serial?.readings?.sides
  : props.ble?.links.flatMap((l) => l.readings?.sides.filter((s) => s.count !== '0') ?? []))

watch([() => prefs.value.transport, () => prefs.value.port], () => {
  if (!prefs.value.port || prefs.value.transport !== 'serial') prefs.value.autoReconnect = false
})
function open() {
  tab.value = 0
  draft.value = structuredClone(props.snapshot.settings)
  problem.value = ''
  token.value = null
  space.value = undefined
  dialog.value?.showModal()
}
async function refresh() {
  try {
    ports.value = await listPorts()
  } catch (e) {
    problem.value = errorMessage(e)
  }
}
function reset() {
  draft.value = { appearance: 'system', experiment: defaults(), directory: null }
  token.value = null
  space.value = undefined
  problem.value = ''
}
async function choose() {
  if (pending.value) return
  pending.value = true
  problem.value = ''
  try {
    const selected = await chooseDefault()
    if (selected) {
      draft.value.directory = selected.path
      token.value = selected.token
      space.value = selected.spaceMiB
    }
  } catch (e) {
    problem.value = errorMessage(e)
  } finally {
    pending.value = false
  }
}
function cancel() {
  if (!pending.value) dialog.value?.close()
}
async function save() {
  if (pending.value || invalid.value) return
  pending.value = true
  problem.value = ''
  try {
    emit('saved', await saveSettings(draft.value, token.value))
    dialog.value?.close()
  } catch (error) {
    problem.value = errorMessage(error)
  } finally {
    pending.value = false
  }
}
defineExpose({ open })
</script>

<template>
  <dialog ref="dialog" aria-labelledby="settings-title" @cancel.prevent="cancel">
    <form novalidate @submit.prevent="save">
      <header class="row">
        <h2 id="settings-title">设置</h2>
        <button type="button" class="icon-button" aria-label="关闭设置" :disabled="pending" @click="cancel">
          <X aria-hidden="true" />
        </button>
      </header>
      <div class="segments" role="group" aria-label="设置分类">
        <button v-for="(name, i) in tabs" :key="name" type="button" :aria-pressed="tab === i"
          @click="tab = i; if (i === 1) refresh()">{{ name }}</button>
      </div>
      <fieldset v-if="tab === 0" :disabled="pending">
        <legend>外观</legend>
        <div class="options">
          <label v-for="item in options" :key="item.value">
            <component :is="item.icon" aria-hidden="true" />
            <span>{{ item.name }}</span>
            <input v-model="draft.appearance" type="radio" name="appearance" :value="item.value" />
          </label>
        </div>
        <div class="grid">
          <label>曲线时间窗<select v-model="prefs.seconds">
            <option v-for="n in [5, 10, 30]" :key="n" :value="n">{{ n }} 秒</option>
          </select></label>
          <label>刷新间隔<select v-model="prefs.refreshMs">
            <option :value="160">160 ms</option><option :value="500">500 ms</option>
          </select></label>
          <label>足底电压显示<select v-model="prefs.millivolts">
            <option :value="false">伏 (V)</option><option :value="true">毫伏 (mV)</option>
          </select></label>
          <label>界面语言<select disabled><option>简体中文</option></select></label>
        </div>
        <p class="hint">保存后立即应用。时间窗和刷新间隔只影响实时曲线。原始电压始终按 V 保存和导出。</p>
      </fieldset>
      <fieldset v-else-if="tab === 1" :disabled="pending">
        <legend>下一次连接</legend>
        <div class="grid">
          <label>首选连接<select v-model="prefs.transport">
            <option value="serial">串口</option><option value="ble">蓝牙</option>
          </select></label>
          <label v-if="prefs.transport === 'serial'">默认串口<select v-model="prefs.port">
            <option :value="null">每次选择</option>
            <option v-if="prefs.port && !ports.some((p) => p.name === prefs.port?.name && p.description === prefs.port?.description)"
              :value="prefs.port">{{ prefs.port.name }} · 当前不可用</option>
            <option v-for="p in ports" :key="p.name" :value="p">{{ p.name }} · {{ p.description }}</option>
          </select></label>
          <template v-if="prefs.transport === 'serial'">
            <label>默认波特率 (bit/s)<input v-model.number="prefs.serial.baudRate" type="number" min="1" max="4294967295" /></label>
            <label>数据位<select v-model="prefs.serial.dataBits"><option v-for="(v, k) in bits" :key="k" :value="k">{{ v }}</option></select></label>
            <label>校验<select v-model="prefs.serial.parity"><option v-for="(v, k) in parity" :key="k" :value="k">{{ v }}</option></select></label>
            <label>停止位<select v-model="prefs.serial.stopBits"><option v-for="(v, k) in stop" :key="k" :value="k">{{ v }}</option></select></label>
            <label>流控<select v-model="prefs.serial.flowControl"><option v-for="(v, k) in flow" :key="k" :value="k">{{ v }}</option></select></label>
            <label class="inline"><input type="checkbox" v-model="prefs.autoReconnect" :disabled="!prefs.port" />意外掉线后重连一次</label>
          </template>
        </div>
        <template v-if="prefs.transport === 'serial'">
          <p class="hint">只尝试原端口与同一设备说明。重连进入预览，需重新核验。当前串口参数保持原样。</p>
          <p class="hint">实际参数　{{ serial?.actual ? configText(serial.actual) : '尚未连接' }}</p>
          <p class="hint">采样设置需在设备管理单脚核对。期望 {{ serial?.rate?.requestedHz ?? '未知' }} Hz · 设备确认 {{ serial?.rate?.confirmedHz ?? '未知' }} Hz</p>
        </template>
        <p v-else class="hint">蓝牙需逐脚选择设备与通知订阅，无法仅凭广播名安全重连。当前协议没有可核验的蓝牙调频入口。</p>
        <p class="hint">实收频率　
          <span v-for="(r, i) in readings" :key="i">{{ r.wireLabel === 'L' ? '右脚' : '左脚' }}
            {{ r.frequencyHz == null || r.interrupted ? '未知' : r.frequencyHz.toFixed(1) + ' Hz' }}　</span>
          <span v-if="!readings?.length">未接收</span>
        </p>
      </fieldset>
      <fieldset v-else-if="tab === 2" :disabled="pending">
        <legend>默认试次位置</legend>
        <div class="row">
          <span class="path">{{ draft.directory ?? '应用数据目录下的 trials' }}</span>
          <button class="secondary" type="button" :disabled="recording" @click="choose"><FolderOpen />选择位置</button>
        </div>
        <p v-if="space !== undefined" class="hint">可用 {{ space.toLocaleString() }} MiB</p>
        <div class="grid">
          <label>默认导出格式<select v-model="prefs.format"><option value="csv">CSV</option><option value="xlsx">Excel (.xlsx)</option></select></label>
          <label>长记录分卷<select v-model="division"><option value="none">不分卷</option><option value="minutes">按时间</option><option value="mib">按大小</option></select></label>
          <template v-if="prefs.division">
            <label v-if="'minutes' in prefs.division">每卷时长 (1–1440 分钟)<input type="number" v-model.number="prefs.division.minutes" /></label>
            <label v-else>每卷大小 (16–16384 MiB)<input type="number" v-model.number="prefs.division.mib" /></label>
          </template>
        </div>
        <p class="hint">保存位置与分卷从下一试次生效。整场按一个编号复核。结束时自动保存，取消导出不撤销记录。</p>
        <details>
          <summary>步态参数快照（可选）</summary>
          <p class="hint">只随新试次保存，供后续分析使用。按六点压降合计填写，不代表绝对载荷。</p>
          <button type="button" class="link" @click="prefs.gait = prefs.gait ? null : { onMv: 0, offMv: 0, stanceMs: 0, swingMs: 0 }">
            {{ prefs.gait ? '不记录步态参数' : '填写步态参数' }}
          </button>
          <div v-if="prefs.gait" class="grid">
            <label>触地 (1–19800 mV)<input type="number" v-model.number="prefs.gait.onMv" /></label>
            <label>离地 (0 至低于触地 mV)<input type="number" v-model.number="prefs.gait.offMv" /></label>
            <label>最小支撑 (1–60000 ms)<input type="number" v-model.number="prefs.gait.stanceMs" /></label>
            <label>最小摆动 (1–60000 ms)<input type="number" v-model.number="prefs.gait.swingMs" /></label>
          </div>
        </details>
      </fieldset>
      <section v-else aria-label="操作帮助">
        <h3>连接与核验</h3>
        <p>在设备管理选择串口或蓝牙，确认原始数据持续更新。串口不出现时检查驱动和占用。逐脚按实物从鞋尖 P6 到鞋跟 P1 核验。蓝牙需分别订阅。</p>
        <h3>空载归零与静止校准</h3>
        <p>平放鞋垫，逐脚归零和校准 IMU。出现移动提示后放稳再试。未校准时可明确选择只记录原始数据。</p>
        <h3>采集与保存</h3>
        <p>新建试次，填写代号、动作和编号，预检后开始。需要停顿时点暂停，继续后另起一段。结束后核对分脚计数和保存状态。</p>
        <h3>离线导出</h3>
        <p>打开历史记录，按代号和试次号定位，检查标记、缺口与选段。选择 CSV 或 Excel 并核对回读摘要。保留原始试次目录。</p>
      </section>
      <p v-if="problem || invalid" class="warning" role="alert">{{ invalid || problem }}</p>
      <footer>
        <small>Smartsole {{ snapshot.version }}</small>
        <button type="button" class="link" :disabled="pending" @click="reset">恢复默认</button>
        <button type="button" class="secondary" :disabled="pending" @click="cancel">取消</button>
        <button class="primary" :disabled="pending || !!invalid">{{ pending ? '保存中…' : '保存' }}</button>
      </footer>
    </form>
  </dialog>
</template>

<style scoped>
dialog { width: min(43rem, 94vw); max-height: 95vh; }
fieldset, section { margin: 1.25rem 0 .5rem; padding: 0; border: none; min-width: 0; }
legend { padding: 0 0 .75rem; font-weight: 600; }
.segments { margin-top: 1rem; flex-wrap: wrap; }
.options { display: grid; grid-template-columns: repeat(3, 1fr); gap: 12px; }
.grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: .8rem; margin-top: .8rem; }
.grid label:not(.inline) { display: grid; gap: .35rem; }
select, input { min-width: 0; }
.path { overflow-wrap: anywhere; flex: 1; }
p, details, h3 { margin-top: .65rem; line-height: 1.55; }
summary { cursor: pointer; }
.options label {
  display: grid;
  justify-items: center;
  gap: 10px;
  padding: 18px 4px 14px;
  border: 1px solid var(--line);
  border-radius: 13px;
  cursor: pointer;
}
.options label:has(:checked) {
  border-color: var(--accent);
  background: var(--tint);
  color: var(--accent);
}
.options label:has(:focus-visible) { outline: 2px solid var(--accent); outline-offset: 2px; }
input[type=radio], input[type=checkbox] { width: 16px; height: 16px; margin: 0; accent-color: var(--accent); }
small { color: var(--muted); margin-right: auto; }
</style>
