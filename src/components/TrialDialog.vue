<script setup lang="ts">
import { computed, nextTick, reactive, ref, watch } from 'vue'
import { CheckCircle2, FolderOpen, Minus, Plus, X } from '@lucide/vue'
import { calibrating, drawing273, footStatus } from '../binding'
import { preferences } from '../preferences'
import { errorMessage, sides } from '../native'
import { chooseDirectory, preflight, startTrial, suggestNumber, trialInfo,
  type TrialDirectory, type TrialDraft, type TrialIdentity } from '../trial'
import type { Overview } from '../ble'
import type { SerialStatus } from '../serial'

const props = defineProps<{ serial: SerialStatus | null | undefined; ble: Overview | undefined; blocked: boolean }>()
const emit = defineEmits<{ devices: []; started: [] }>()
const dialog = ref<HTMLDialogElement>()
const subject = ref<HTMLInputElement>()
const directory = ref<TrialDirectory>()
const fields = reactive<TrialIdentity>({ subject: '', activity: '平地步行', number: '01', side: 'R', note: '', rawOnly: false })
const checking = ref(false)
const starting = ref(false)
const message = ref('')
const suggestion = ref('')
const available = ref<number>()
const reviewed = ref('')
let requestId = ''
let priorOptions = preferences.value

function current(side: typeof sides[number]) {
  const serial = footStatus(side, props.serial)
  const bluetooth = footStatus(side, null, props.ble?.links)
  if (bluetooth.check?.verified || !serial.epoch) return bluetooth.link ? bluetooth : serial
  return serial
}
const selected = computed(() => sides.filter((s) => fields.side === 'both' || fields.side === s.short).map(current))
const ready = computed(() => selected.value.every(({ check }) =>
  check?.calibration.pressure.state === 'ready' && check.calibration.imu.state === 'ready'))
const payload = computed<TrialDraft | undefined>(() => {
  if (!directory.value) return
  const inputs: TrialDraft['inputs'] = [null, null]
  for (const { side, check } of selected.value) {
    if (check?.receipt) inputs[side.short === 'L' ? 0 : 1] = { receipt: check.receipt, ticket: check.ticket }
  }
  return { ...fields, directory: directory.value.token, inputs }
})
const signature = computed(() => JSON.stringify(payload.value))
const locked = computed(() => starting.value || checking.value)
const canStart = computed(() => !locked.value && !props.blocked && !!reviewed.value && reviewed.value === signature.value
  && selected.value.every((f) => f.check?.verified && f.reading?.latest && !f.reading.interrupted
    && !f.sampling && !calibrating(f.check.calibration)) && (fields.rawOnly || ready.value))

function clearCheck() {
  reviewed.value = ''
  suggestion.value = ''
  available.value = undefined
  message.value = ''
}
watch(signature, clearCheck, { flush: 'sync' })

let edit = 0
async function renumber() {
  const { subject, activity } = fields
  const request = ++edit
  if (!subject.trim() || !activity.trim()) return
  try {
    const number = await suggestNumber(subject, activity)
    if (request === edit && fields.subject === subject && fields.activity === activity && !locked.value && number) {
      fields.number = number
    }
  } catch (e) {
    if (request === edit) message.value = errorMessage(e)
  }
}

function step(delta: number) {
  edit++
  if (!/^\d{1,31}$/.test(fields.number)) return
  const n = BigInt(fields.number) + BigInt(delta)
  if (n >= 0n) fields.number = String(n).padStart(fields.number.length, '0')
}

async function open(previous?: TrialIdentity, repeatId?: string, resume = false) {
  if (!dialog.value || dialog.value.open || locked.value) return
  edit++
  clearCheck()
  if (!resume || priorOptions !== preferences.value) directory.value = undefined
  priorOptions = preferences.value
  if (!resume) {
    const left = current(sides[0]).check?.verified && !current(sides[1]).check?.verified
    fields.subject = previous?.subject ?? ''
    fields.number = previous?.number ?? '01'
    fields.activity = previous?.activity ?? '平地步行'
    fields.side = previous?.side ?? (left ? 'L' : 'R')
    fields.rawOnly = !repeatId && !!previous?.rawOnly
    fields.note = repeatId ? '' : previous?.note ?? ''
  }
  checking.value = true
  dialog.value.showModal()
  try {
    if (!directory.value) {
      const info = await trialInfo(repeatId)
      directory.value = info.directory
      if (info.suggestion) fields.number = info.suggestion
    }
  } catch (e) {
    message.value = errorMessage(e)
  } finally {
    checking.value = false
    await nextTick()
    subject.value?.focus()
  }
}

async function choose() {
  if (locked.value) return
  checking.value = true
  try {
    const result = await chooseDirectory()
    if (result) directory.value = result
  } catch (e) {
    clearCheck()
    message.value = errorMessage(e)
  } finally {
    checking.value = false
  }
}

async function check() {
  if (locked.value || !payload.value) return
  clearCheck()
  const before = signature.value
  checking.value = true
  try {
    const result = await preflight(payload.value)
    if (signature.value !== before) return
    if (!result.ok) {
      message.value = result.message
      suggestion.value = result.suggestion
    } else {
      available.value = result.spaceMiB
      reviewed.value = before
      requestId = crypto.randomUUID()
    }
  } catch (e) {
    message.value = errorMessage(e)
  } finally {
    checking.value = false
  }
}

async function start() {
  if (!canStart.value || !payload.value) return
  starting.value = true
  try {
    await startTrial(payload.value, requestId)
    dialog.value?.close()
    emit('started')
  } catch (e) {
    clearCheck()
    message.value = errorMessage(e)
  } finally {
    starting.value = false
  }
}

function devices() {
  dialog.value?.close()
  emit('devices')
}

defineExpose({ open })
</script>

<template>
  <dialog ref="dialog" aria-labelledby="trial-title" @cancel="locked && $event.preventDefault()">
    <form @submit.prevent="check" autocomplete="off">
      <header class="row">
        <h2 id="trial-title">新建试次</h2>
        <button type="button" class="icon-button" aria-label="关闭新建试次" :disabled="locked" @click="dialog?.close()">
          <X aria-hidden="true" />
        </button>
      </header>
      <fieldset :disabled="locked">
        <label for="subject-code">受试者编号</label>
        <input id="subject-code" ref="subject" v-model="fields.subject" @change="renumber" required maxlength="64" placeholder="例如 P012" />
        <label for="activity">动作类型</label>
        <input id="activity" v-model="fields.activity" @change="renumber" list="activities" required maxlength="64" placeholder="选择或输入动作" />
        <datalist id="activities">
          <option v-for="name in ['平地步行', '原地站立', '下蹲', '慢跑']" :key="name" :value="name" />
        </datalist>
        <label for="trial-number">试次编号</label>
        <div class="number">
          <input id="trial-number" v-model="fields.number" @input="edit++" required maxlength="32" />
          <button type="button" class="icon-button" aria-label="减小试次编号" :disabled="!/^\d{1,31}$/.test(fields.number)" @click="step(-1)"><Minus /></button>
          <button type="button" class="icon-button" aria-label="增大试次编号" :disabled="!/^\d{1,31}$/.test(fields.number)" @click="step(1)"><Plus /></button>
        </div>
        <span>采集范围</span>
        <div class="segments" role="group" aria-label="采集范围">
          <button v-for="s in sides" :key="s.id" type="button" :aria-pressed="fields.side === s.short"
            @click="fields.side = s.short">{{ s.label }}</button>
          <button type="button" :aria-pressed="fields.side === 'both'" @click="fields.side = 'both'">双脚</button>
        </div>
        <label for="trial-note">备注</label>
        <textarea id="trial-note" rows="1" v-model="fields.note" maxlength="1000" placeholder="选填，例如鞋码、场地" />
      </fieldset>
      <section aria-labelledby="trial-check">
        <div class="row">
          <h3 id="trial-check">采集检查</h3>
          <button class="link" type="button" :disabled="locked" @click="devices">设备管理</button>
        </div>
        <template v-for="f in selected" :key="f.side.id">
          <div class="row signal">
            <span class="inline" :class="f.reading?.latest ? f.side.id : 'hint'"><span class="dot"></span>{{ f.side.label }}</span>
            <span>{{ f.source ?? '—' }} · {{ f.status }}</span>
            <span>{{ f.reading?.frequencyHz == null ? '—' : f.reading.frequencyHz.toFixed(1) + ' Hz' }}</span>
          </div>
          <p v-if="f.conflict" class="warning">{{ f.conflict }}</p>
          <p v-else-if="f.sampling" class="warning">请先停止诊断留样。</p>
          <p v-else-if="!f.check?.verified" class="hint">先在设备管理完成{{ f.side.label }}的六点核验。</p>
          <p v-else class="hint">
            压力归零 {{ f.check.calibration.pressure.state === 'ready' ? '已完成' : '未完成' }} ·
            IMU 校准 {{ f.check.calibration.imu.state === 'ready' ? '已完成' : '未完成' }} ·
            {{ f.check.layout === drawing273 ? '273 mm 图纸暂用' : f.check.layout ? '273 mm 实物已核对' : '仅通道' }}
          </p>
        </template>
        <p v-if="fields.side === 'both'" class="warning">双脚并发录制待实机核对。两侧按各自接收时刻保存，不保证同步。</p>
        <label class="inline consent">
          <input type="checkbox" v-model="fields.rawOnly" :disabled="locked" />仅采集原始数据
        </label>
        <p class="hint" v-if="!ready || fields.rawOnly">未校准可选此项。保留电压和六轴原值，不应用基线或姿态参考。</p>
      </section>
      <div class="row folder">
        <span class="inline"><FolderOpen aria-hidden="true" />保存位置</span>
        <span class="hint path" :title="directory?.path">{{ directory?.path || '未选择' }}</span>
        <button class="link" type="button" :disabled="locked" @click="choose">更换</button>
      </div>
      <p v-if="message" class="warning" role="alert">{{ message }}
        <button v-if="suggestion" class="link" type="button" @click="fields.number = suggestion">改为 {{ suggestion }}</button>
      </p>
      <p v-else-if="reviewed" class="inline success" role="status">
        <CheckCircle2 aria-hidden="true" />预检通过 · 可用 {{ available?.toLocaleString() }} MiB
      </p>
      <footer>
        <button class="secondary" type="button" :disabled="locked" @click="dialog?.close()">取消</button>
        <button class="secondary" type="submit" :disabled="locked || !directory">预检</button>
        <button class="primary" type="button" :disabled="!canStart" @click="start">{{ starting ? '启动中' : '开始采集' }}</button>
      </footer>
    </form>
  </dialog>
</template>

<style scoped>
dialog { width: min(580px, 94vw); max-height: 94vh; padding: 1.25rem 1.6rem; }
fieldset { border: 0; display: grid; grid-template-columns: 7em minmax(0, 1fr); align-items: center; gap: .65rem; padding: 0; margin: 1rem 0; }
fieldset, section { min-width: 0; }
.number { display: grid; grid-template-columns: minmax(0, 1fr) auto auto; align-items: center; gap: .25rem; }
.segments button { flex: 1; }
.segments button[aria-pressed=true] { background: var(--action); color: white; }
textarea { resize: vertical; max-height: 8rem; }
section, .folder { padding-block: .5rem; border-top: 1px solid var(--line); }
.signal { font-size: .94rem; margin: .2rem 0 .4rem; flex-wrap: wrap; }
.dot { background: currentColor; }
.consent { margin: .65rem 0 .3rem; }
.consent input { width: 1.05rem; height: 1.05rem; margin: 0; accent-color: var(--action); }
.folder { margin-top: .25rem; }
.path { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; direction: rtl; text-align: right; flex: 1; }
.folder .inline { flex-shrink: 0; }
.success { font-size: .9rem; color: var(--right); }
.warning { padding: .25rem 0; }
footer { position: sticky; bottom: 0; background: var(--paper); margin-top: .45rem; padding-top: .9rem; }
@media (max-height: 650px) {
  dialog { max-height: 97vh; padding: .6rem 1.4rem; }
  fieldset { margin: .45rem 0; gap: .35rem; }
  section, .folder { padding-block: .15rem; }
  .signal { margin: .15rem 0; }
  .consent { margin: .3rem 0 .15rem; }
  footer { margin-top: .2rem; padding-top: .45rem; }
}
</style>
