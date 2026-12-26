<script setup lang="ts">
import { onUnmounted, ref, shallowRef } from 'vue'
import { Download, FolderOpen } from '@lucide/vue'
import { errorMessage } from '../native'
import { preferences } from '../preferences'
import { chooseExport, exportStatus, exportTrial, showExport, type Interval, type TrialDirectory } from '../trial'

const props = defineProps<{ id: string; number: string; count: number; incomplete: boolean; interval?: Interval | undefined }>()
const dialog = ref<HTMLDialogElement>()
const part = ref(false)
const format = ref(preferences.value.format)
const folder = shallowRef<TrialDirectory>()
const job = ref('')
const cancelling = ref(false)
const status = shallowRef<Awaited<ReturnType<typeof exportStatus>>>()
const result = shallowRef<Awaited<ReturnType<typeof exportTrial>>>()
const problem = ref('')
let timer = 0

function open() {
  result.value = undefined
  problem.value = ''
  format.value = preferences.value.format
  part.value = !!props.interval
  dialog.value?.showModal()
}

async function choose() {
  try {
    const choice = await chooseExport()
    if (choice) folder.value = choice
  } catch (e) { problem.value = errorMessage(e) }
}

async function poll(token: string) {
  try {
    const current = await exportStatus(token, cancelling.value)
    if (job.value === token) status.value = current
  } catch (e) {
    if (job.value === token) problem.value = errorMessage(e)
  }
  if (job.value === token) timer = window.setTimeout(() => poll(token), 250)
}

async function start() {
  if (job.value) return
  const token = crypto.randomUUID()
  job.value = token
  cancelling.value = false
  status.value = null
  problem.value = ''
  const range = part.value && props.interval
  timer = window.setTimeout(() => poll(token), 100)
  try {
    result.value = await exportTrial(token, props.id, folder.value?.token ?? null,
      range ? { fromNs: range.fromNs, untilNs: range.untilNs } : null, format.value)
    problem.value = ''
  } catch (e) {
    problem.value = errorMessage(e)
  } finally {
    window.clearTimeout(timer)
    job.value = ''
  }
}

async function reveal() {
  if (!result.value) return
  try { await showExport(result.value.token) }
  catch (e) { problem.value = errorMessage(e) }
}

onUnmounted(() => {
  window.clearTimeout(timer)
  if (job.value) void exportStatus(job.value, true).catch(() => {})
  job.value = ''
})
</script>

<template>
  <button class="secondary" @click="open"><Download />导出</button>
  <dialog ref="dialog" aria-label="导出原始数据" @cancel="job && $event.preventDefault()">
    <h2>导出原始数据</h2>
    <p class="hint">试次 {{ number }} · 已提交 {{ count.toLocaleString() }} 帧</p>
    <p v-if="incomplete" class="warning">本次未完成，仅导出已提交的记录。未知缺失数量保留为空。</p>
    <template v-if="result">
      <p role="status">已回读核对 {{ result.count.toLocaleString() }} 帧 · 左 {{ result.counts[0].toLocaleString() }} 帧 · 右 {{ result.counts[1].toLocaleString() }} 帧</p>
      <p class="hint">{{ result.gaps }} 处缺口
        <template v-if="result.firstRecord !== null"> · 首条 #{{ result.firstRecord }} · 末条 #{{ result.lastRecord }}</template>
      </p>
      <p class="path">{{ result.path }}</p>
    </template>
    <template v-else>
      <div class="options">
        <label>导出范围
          <select v-model="part" :disabled="!!job">
            <option :value="false">完整试次</option>
            <option v-if="interval" :value="true">当前选段 · {{ interval.counts[0] + interval.counts[1] }} 帧</option>
          </select>
        </label>
        <label>文件格式
          <select v-model="format" :disabled="!!job">
            <option value="csv">CSV 表组</option>
            <option value="xlsx">Excel 工作簿</option>
          </select>
        </label>
      </div>
      <p v-if="part && interval" class="hint">[{{ interval.fromNs }}, {{ interval.untilNs }}) ns · 左 {{ interval.counts[0] }} 帧 · 右 {{ interval.counts[1] }} 帧</p>
      <p v-if="format === 'csv'" class="hint">含试次、设备、原始观测、事件和质量。编号与自由文本带 T: 前缀，还原规则见 README.txt。</p>
      <p v-else class="hint">原始观测每 1,048,575 行自动分表。可在工作簿「目录」核对各表的左右脚帧数和首末记录号。</p>
      <div class="row">
        <p class="path">{{ folder?.path ?? '应用数据目录下的 exports 文件夹' }}</p>
        <button class="link" :disabled="!!job" @click="choose"><FolderOpen />另选目录</button>
      </div>
      <div v-if="job" role="status">
        <p>{{ cancelling ? '正在取消' : status?.checking ? '回读核对中' : status?.total ? '写入观测' : '核对试次中' }}
          <template v-if="status?.total"> · {{ status.done.toLocaleString() }} / {{ status.total.toLocaleString() }}</template>
        </p>
        <progress :max="status?.total || 1" :value="status?.total && !status.checking ? status.done : undefined" />
      </div>
    </template>
    <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
    <footer>
      <button v-if="job" class="secondary" :disabled="cancelling" @click="cancelling = true">取消导出</button>
      <template v-else>
        <button class="secondary" @click="dialog?.close()">关闭</button>
        <button v-if="result" class="primary" @click="reveal"><FolderOpen />打开导出位置</button>
        <button v-else class="primary" @click="start">{{ problem ? '重试导出' : '开始导出' }}</button>
      </template>
    </footer>
  </dialog>
</template>

<style scoped>
dialog { width: min(32rem, 94vw); }
.options { display: grid; grid-template-columns: 1.25fr 1fr; gap: .8rem; margin-top: 1rem; }
label { display: grid; gap: .35rem; font-size: .9rem; color: var(--muted); }
select { min-width: 0; color: var(--ink); }
p { margin: .65rem 0; line-height: 1.55; }
.path { font-size: .92rem; flex: 1; overflow-wrap: anywhere; }
progress { width: 100%; accent-color: var(--accent); }
</style>
