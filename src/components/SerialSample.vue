<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { Check, ChevronDown, CircleDot, Flag, FolderOpen, Square } from '@lucide/vue'
import { useBleCommand } from '../ble'
import { isSampling, type SampleMode, type SerialAction, type SerialStatus } from '../serial'

const props = defineProps<{
  status: SerialStatus | null | undefined
  pending: boolean
  directory: string
}>()
const emit = defineEmits<{ send: [action: SerialAction] }>()
const { send: openFolder, problem: folderError } = useBleCommand()
const modes = {
  left: '左脚六点', right: '右脚六点', both: '双足同口', raw: '排查原文',
} as const
const instructions = {
  left: '只给左脚供电，核对 R 报文。保持空载开始，依次按下、松开六个实物点。',
  right: '只给右脚供电，核对 L 报文。保持空载开始，依次按下、松开六个实物点。',
  both: '同一串口应同时收到 L 和 R。空载开始，先按下并松开左脚第 1 点，再对右脚第 1 点重复。',
  raw: '原文从点击开始后记录，文件标为不完整。若本次连接已出现来源冲突，另附首次冲突和前一条异常的脱敏结构。',
}
const panel = ref<HTMLElement>()
const expanded = ref(false)
const chosen = ref<SampleMode>()
const hardware = ref('')
const firmware = ref('')
const confirmed = ref(false)
const earlyStop = ref<HTMLDialogElement>()
const stoppingId = ref('')
const sample = computed(() => props.status?.sample)
const active = computed(() => isSampling(props.status))
const record = computed(() => sample.value?.recording)
const recent = computed(() => sample.value?.recent ?? [])
const selection = computed(() => chosen.value === 'raw'
  ? sample.value?.available.raw : !!chosen.value && chosen.value === sample.value?.available.guided)
const validLabel = (label: string) => {
  const trimmed = label.trim()
  const compact = trimmed.replace(/[ .-]/g, '')
  return /^[\p{L}\p{N} ._+-]{0,32}$/u.test(trimmed) && !/^[\da-f]{12}$/i.test(compact)
}
const valid = computed(() => validLabel(hardware.value) && validLabel(firmware.value))
const eligible = computed(() => props.status?.phase === 'connected' && !active.value && !!selection.value)
const ready = computed(() => eligible.value && valid.value && confirmed.value && !props.pending)
const guidance = computed(() => {
  if (props.status?.phase === 'connected' && props.status.readings?.conflict) {
    if (chosen.value !== 'raw') return '来源冲突，重连前只能选择「排查原文」。'
    return eligible.value ? '可保留故障片段。请先保存，再分脚重连。' : '等待串口收到原始字节。'
  }
  if (!chosen.value) return '按实物选择留样方式。单脚换侧前请断开串口，再连接主机。'
  if (props.status?.phase !== 'connected') return '请先连接主机串口，等待真实数据。'
  if (['querying', 'setting'].includes(props.status.rate?.state ?? '')) return '请等设备回复采样率命令后再留样。'
  if (eligible.value) return '来源可用，实物足侧和点位仍需核验。'
  if (chosen.value === 'raw') return '等待串口收到原始字节。'
  if (chosen.value === 'both') return '等待同一串口同时收到 L 和 R 有效行。'
  if (sample.value?.available.guided === 'both' || props.status.rate?.state === 'conflict') {
    return '本次连接已出现两侧。请给另一只鞋垫断电，重新连接串口。'
  }
  if (sample.value?.available.guided) return '报文对应的实物足侧与选择不符。请核对实物及供电。'
  return '请等待对应足侧的有效行，检查主机与鞋垫的连接。'
})
const next = computed(() => (record.value?.step ?? 0) + 1)
const point = computed(() => record.value?.mode === 'both'
  ? (next.value <= 2 ? '左脚' : '右脚') + '第 1 点'
  : '第 ' + Math.ceil(next.value / 2) + ' 点')
const action = computed(() => (next.value % 2 ? '按下' : '松开') + point.value)
const allMarked = computed(() => !!record.value && record.value.step === record.value.totalSteps)
const finalReady = computed(() => allMarked.value && !!record.value?.segmentReady && !record.value.problem)

async function reveal() {
  expanded.value = true
  await nextTick()
  panel.value?.scrollIntoView({ block: 'start' })
}
function start() {
  if (!props.status || !chosen.value || !ready.value) return
  emit('send', { type: 'sample', epoch: props.status.epoch, request: {
    type: 'start', ticket: props.status.sample.ticket, mode: chosen.value, confirmed: confirmed.value,
    hardware: hardware.value.trim(), firmware: firmware.value.trim(),
  } })
  confirmed.value = false
}
function mark() {
  const row = record.value
  if (!props.status || !row?.segmentReady || row.problem || allMarked.value || props.pending) return
  emit('send', { type: 'sample', epoch: props.status.epoch, request: { type: 'mark', sampleId: row.id, step: next.value } })
}
function stop(sampleId: string) {
  earlyStop.value?.close()
  if (!props.status || !sampleId || record.value?.id !== sampleId || props.pending) return
  emit('send', { type: 'sample', epoch: props.status.epoch, request: { type: 'stop', sampleId } })
}
function requestStop() {
  const row = record.value
  if (!row) return
  if (finalReady.value || row.problem) return stop(row.id)
  stoppingId.value = row.id
  earlyStop.value?.showModal()
}
watch([chosen, eligible, () => props.status?.epoch], () => { confirmed.value = false })
watch(() => props.status?.epoch, () => {
  chosen.value = undefined
  hardware.value = ''
  firmware.value = ''
})
watch(valid, (ok) => { if (!ok) confirmed.value = false })
watch(() => record.value?.id, (id) => {
  earlyStop.value?.close()
  if (id) void reveal()
}, { immediate: true })
watch(() => sample.value?.closeBlocked, (blocked) => { if (blocked) void reveal() })
watch(() => recent.value[0]?.id, (id) => { if (id) void reveal() })
</script>

<template>
  <section ref="panel" class="sample" aria-labelledby="serial-sample-title">
    <div class="row head">
      <div>
        <h3 id="serial-sample-title">串口原始留样</h3>
        <p v-if="!active && status?.readings?.conflict" class="hint">如需保留故障片段，请在断开前选择「准备留样 → 排查原文」。</p>
        <p v-else-if="!active" class="hint">单脚六点按压与双足同口核对 · 仅保存到本机</p>
      </div>
      <div class="inline">
        <button v-if="recent.length" class="link" @click="openFolder({ type: 'showDirectory' })">
          <FolderOpen aria-hidden="true" />打开留样目录
        </button>
        <button v-if="!active" class="secondary" :aria-expanded="expanded" aria-controls="serial-form"
          @click="expanded ? expanded = false : reveal()">
          {{ expanded ? '收起留样' : '准备留样' }}<ChevronDown aria-hidden="true" />
        </button>
      </div>
    </div>
    <p v-if="folderError" class="warning" role="alert">{{ folderError }}</p>
    <div id="serial-form" v-show="expanded || active">
      <p v-if="sample?.saving" class="saving" role="status">
        {{ record ? '正在写入并回读，请稍候…' : '正在创建本地留样…' }}
      </p>
      <div v-else-if="record" class="current">
        <div class="row">
          <strong class="inline"><CircleDot aria-hidden="true" />{{ modes[record.mode] }} · 留样中</strong>
          <span class="hint">代次 {{ status?.epoch.slice(0, 8) }} · {{ record.blocks }} 块 · {{ record.bytes }} 字节</span>
        </div>
        <div v-if="record.mode !== 'raw'" class="progress" aria-label="实物操作进度" role="list">
          <span v-for="n in record.totalSteps / 2" :key="n" role="listitem"
            :class="{ done: record.step >= n * 2, here: Math.floor(record.step / 2) === n - 1 }">
            <Check v-if="record.step >= n * 2" aria-hidden="true" />
            {{ record.mode === 'both' ? n === 1 ? '左脚第 1 点' : '右脚第 1 点' : '第 ' + n + ' 点' }}
          </span>
        </div>
        <p class="hint counts">
          <span class="left">左脚 {{ record.frames[0] }} 行</span>
          <span class="right">右脚 {{ record.frames[1] }} 行</span>
          <span v-if="record.mode !== 'raw'">当前段 左脚 {{ record.segmentFrames[0] }} · 右脚 {{ record.segmentFrames[1] }}</span>
        </p>
        <p v-if="record.problem" role="alert" class="warning">{{ record.problem }}</p>
        <p v-else role="status" aria-label="当前留样动作">
          <template v-if="!record.segmentReady">等待当前动作后的有效行…</template>
          <template v-else-if="allMarked">操作已标记。继续空载数秒，再停止并保存。</template>
          <template v-else>保持{{ record.step % 2 ? '按压' : '空载' }}数秒，{{ action }}时点击标记。</template>
        </p>
        <div class="row buttons">
          <button class="secondary" :disabled="pending" @click="requestStop">
            <Square aria-hidden="true" />{{ finalReady ? '停止并保存' : '停止并保留片段' }}
          </button>
          <button v-if="!allMarked && !record.problem" class="primary"
            :disabled="pending || !record.segmentReady" @click="mark" @keydown.enter="$event.repeat && $event.preventDefault()">
            <Flag aria-hidden="true" />标记{{ action }}
          </button>
        </div>
      </div>
      <template v-else>
        <div class="row options">
          <div role="group" aria-label="留样方式" class="segments">
            <button v-for="(label, mode) in modes" :key="mode" :aria-pressed="chosen === mode"
              :disabled="pending" @click="chosen = mode">{{ label }}</button>
          </div>
        </div>
        <p v-if="chosen" class="instructions">{{ instructions[chosen] }}</p>
        <div class="versions">
          <label>硬件版本<input v-model="hardware" maxlength="32" placeholder="未知可留空"
            :aria-invalid="!validLabel(hardware)" /></label>
          <label>固件版本<input v-model="firmware" maxlength="32" placeholder="未知可留空"
            :aria-invalid="!validLabel(firmware)" /></label>
        </div>
        <p v-if="!valid" class="warning" role="alert">只填简短版本号，请勿填写地址、路径或个人信息。</p>
        <p role="status" aria-label="留样条件" class="hint">{{ guidance }}</p>
        <div class="row buttons">
          <label class="inline"><input v-model="confirmed" :disabled="!eligible || !valid || pending" type="checkbox" />
            {{ chosen === 'raw' ? '我已辨认主机，同意保留排查片段和脱敏结构' : '我已核对实物足侧、供电和报文标识，鞋垫空载' }}
          </label>
          <button class="primary" :disabled="!ready" @click="start">
            <CircleDot aria-hidden="true" />{{ chosen === 'raw' ? '开始保留原文' : '开始串口留样' }}
          </button>
        </div>
      </template>
      <p v-if="directory" class="hint path">留样位置　<span>{{ directory }}</span></p>
      <details>
        <summary>如何按压和保存</summary>
        <ol>
          <li>先单脚供电，左脚核对 R 报文，右脚核对 L 报文，保持空载并开始。换脚前断开串口，重新连接。</li>
          <li>记下六个实物点的固定顺序。先空载约 5 秒，再依次按下、松开，每个状态保持约 3 秒，动作发生时点击对应标记。点位顺序不代表 FSR 通道号。</li>
          <li>最后松开约 5 秒后停止并保存。双足同口时，两脚同时发送，先按下、松开左脚第 1 点，再对右脚重复。</li>
          <li>核对「已保存并回读」和文件代号。原文可能包含设备标识，请保留在本机。完整文件仍需人工检查。</li>
        </ol>
      </details>
    </div>
    <div v-if="recent.length && !active" class="results" aria-label="本次运行的串口留样" role="region">
      <article v-for="item in recent.slice(0, expanded ? 16 : 1)" :key="item.id" class="receipt">
        <div class="row">
          <strong :class="{ warning: !item.complete }">
            {{ modes[item.mode] }} · {{ item.verified ? item.complete ? '已保存并回读' : '已保留不完整片段' : '文件未确认' }}
          </strong>
          <span class="hint">代次 {{ item.epoch.slice(0, 8) }} · 左脚 {{ item.frames[0] }} · 右脚 {{ item.frames[1] }} · {{ item.marks }} 个标记</span>
        </div>
        <code>{{ item.file }}</code>
        <p class="hint">{{ item.detail }}　{{ item.blocks }} 块 · {{ item.bytes }} 字节</p>
      </article>
    </div>
    <dialog ref="earlyStop" aria-labelledby="stop-title">
      <h2 id="stop-title">提前结束留样？</h2>
      <p>当前操作或数据还不完整。停止后会保留已接收的片段，需要重新开始才能完成整套操作。</p>
      <footer>
        <button class="secondary" autofocus @click="earlyStop?.close()">继续留样</button>
        <button class="primary" :disabled="pending" @click="stop(stoppingId)">确认停止</button>
      </footer>
    </dialog>
  </section>
</template>

<style scoped>
.sample { border-top: 1px solid var(--line); padding: 18px 0; scroll-margin-top: 14px; min-width: 0; }
.head p, h3 + p { margin-top: 6px; }
.row { flex-wrap: wrap; }
.head [aria-expanded=true] .lucide { transform: rotate(180deg); }
.options, .buttons, .saving { margin-top: 16px; }
.versions { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; margin: 16px 0 12px; }
.versions label { display: grid; gap: 7px; min-width: 0; color: var(--muted); font-size: .9rem; }
.instructions { margin-top: 14px; font-size: .95rem; line-height: 1.6; }
.buttons label { font-size: .92rem; }
.buttons input { flex: 0 0 auto; width: 1.1rem; height: 1.1rem; accent-color: var(--accent); margin-left: 0; }
.path { margin-block: 14px 10px; }
.path span, code { color: var(--ink); user-select: all; overflow-wrap: anywhere; }
details { margin-top: 10px; }
ol { font-size: .9rem; color: var(--muted); line-height: 1.8; padding-left: 1.6em; }
.current { background: var(--sidebar); border-radius: 14px; padding: 18px; margin-top: 16px; }
.current strong .lucide { color: var(--accent); }
.progress { display: flex; gap: .45rem; margin: 16px 0; font-size: .9rem; }
.progress span { display: flex; flex: 1; align-items: center; justify-content: center; gap: .35rem; min-height: 2.4rem; background: var(--paper); border-radius: 8px; color: var(--muted); }
.progress .here { color: white; background: var(--action); }
.progress .done { color: var(--accent); background: var(--tint); }
.counts { margin: 14px 0 10px; display: flex; gap: 18px; flex-wrap: wrap; }
.counts, .receipt { font-variant-numeric: tabular-nums; }
.receipt { display: grid; gap: 8px; padding-top: 14px; margin-top: 14px; border-top: 1px solid var(--line); }
.receipt .warning { padding: 0; font-size: 1rem; }
code { font-size: .95rem; }
dialog { width: min(440px, 92vw); }
dialog p { margin-top: 12px; line-height: 1.6; }
</style>
