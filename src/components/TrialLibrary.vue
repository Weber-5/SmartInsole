<script setup lang="ts">
import { onMounted, ref, shallowRef } from 'vue'
import TrialRecovery from './TrialRecovery.vue'
import { Search, Trash2 } from '@lucide/vue'
import { errorMessage } from '../native'
import { footName, listTrials, previewRemoval, removeTrial, type TrialItem } from '../trial'

const props = defineProps<{ current?: string | undefined }>()
const emit = defineEmits<{ open: [id: string | undefined] }>()
const subject = ref('')
const activity = ref('')
const number = ref('')
const date = ref('')
const rows = shallowRef<TrialItem[]>([])
const message = ref('')
const problem = ref('')
const busy = ref(false)
const pending = ref(false)
const confirm = ref<HTMLDialogElement>()
const removal = shallowRef<Awaited<ReturnType<typeof previewRemoval>>>()
let query = 0
const day = (t: number) => new Date(t).toLocaleDateString('zh-CN')
const time = (t: number) => new Date(t).toLocaleTimeString('zh-CN', { hour12: false })

async function refresh(preferred?: string) {
  const generation = ++query
  problem.value = ''
  busy.value = true
  const first = date.value ? new Date(date.value + 'T00:00:00') : null
  const next = first && new Date(first.getFullYear(), first.getMonth(), first.getDate() + 1)
  try {
    const items = await listTrials({
      subject: subject.value, activity: activity.value, number: number.value,
      dayStartMs: first?.getTime() ?? null, dayEndMs: next?.getTime() ?? null,
    })
    if (generation !== query) return
    rows.value = items
    const id = items.find((item) => item.id === preferred && item.info)?.id ?? items.find((item) => item.info)?.id
    emit('open', id)
  } catch (e) {
    if (generation === query) problem.value = errorMessage(e)
  } finally {
    if (generation === query) busy.value = false
  }
}
function reset() {
  subject.value = activity.value = number.value = date.value = ''
  void refresh()
}
function recovered(id: string, result: string) {
  message.value = result
  subject.value = activity.value = number.value = date.value = ''
  void refresh(id)
}
async function prepare(id: string) {
  if (pending.value) return
  problem.value = message.value = ''
  pending.value = true
  try {
    removal.value = await previewRemoval(id)
    confirm.value?.showModal()
  } catch (e) {
    problem.value = errorMessage(e)
  } finally {
    pending.value = false
  }
}
async function remove() {
  if (pending.value || !removal.value) return
  pending.value = true
  const { details, token } = removal.value
  try {
    const result = await removeTrial(details.id, token)
    message.value = '已从历史移除，原始分卷保留在 ' + result.path
    confirm.value?.close()
    await refresh(props.current)
  } catch (e) {
    problem.value = errorMessage(e)
  } finally {
    pending.value = false
  }
}
onMounted(() => refresh(props.current))
defineExpose({ refresh })
</script>

<template>
  <section class="library" aria-label="历史检索">
    <form @submit.prevent="refresh()">
      <label>日期<input type="date" v-model="date" /></label>
      <label>受试者<input v-model="subject" placeholder="全部" maxlength="64" /></label>
      <label>动作<input v-model="activity" placeholder="全部" maxlength="64" /></label>
      <label>试次号<input v-model="number" placeholder="全部" maxlength="32" /></label>
      <button type="submit" class="secondary"><Search />查找</button>
      <button type="button" class="link" @click="reset">清空筛选</button>
      <TrialRecovery :item="rows.find(row => row.id === current)" @updated="recovered" />
    </form>
    <p v-if="busy" class="hint">正在核对目录…</p>
    <p v-else-if="!rows.length && !problem && (date || subject || activity || number)" class="hint">没有符合筛选条件的记录。</p>
    <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
    <p v-if="message" role="status" class="hint">{{ message }}</p>
    <div v-if="rows.length" class="list" aria-label="试次列表" tabindex="0">
      <template v-for="(item, i) in rows" :key="item.id">
        <h3 v-if="!i || day(rows[i - 1]?.info?.startedMs ?? 0) !== day(item.info?.startedMs ?? 0)">
          {{ item.info ? day(item.info.startedMs) : '位置或记录待核对' }}
        </h3>
        <div class="entry">
          <button :aria-pressed="item.id === current" :disabled="!item.info" :title="item.path" @click="emit('open', item.id)">
            <strong>{{ item.subject }} · {{ item.activity }} · {{ item.number }}</strong>
            <template v-if="item.info">
              <span>{{ time(item.info.startedMs) }} · {{ footName(item.info.side) }} ·
                {{ item.info.durationMs === null ? '时长未知' : (item.info.durationMs / 1000).toFixed(2) + ' s' }}</span>
              <span>左 {{ item.info.counts[0] }} · 右 {{ item.info.counts[1] }} · {{ item.info.rawOnly ? '仅原始' : '含校准' }}</span>
              <span :class="{ warning: item.info.state !== 'completed' || item.info.gaps }">
                {{ item.info.state === 'completed' ? '已保存' : '未完成' }}{{ item.info.gaps ? ' · ' + item.info.gaps + ' 处缺口' : '' }}
              </span>
            </template>
            <span v-else-if="item.active">其他窗口采集中，结束后可复核</span>
            <span v-else class="warning">文件缺失或损坏，请核对原目录或恢复记录　{{ item.path }}</span>
          </button>
          <button v-if="item.info && item.id === current" class="icon-button" :disabled="pending"
            aria-label="删除试次" title="删除试次" @click="prepare(item.id)"><Trash2 /></button>
        </div>
      </template>
    </div>
    <dialog ref="confirm" aria-labelledby="deletion-title" @cancel="pending && $event.preventDefault()">
      <template v-if="removal">
        <h2 id="deletion-title">删除所选试次？</h2>
        <h3>{{ removal.details.subject }} · {{ removal.details.activity }} · 试次 {{ removal.details.number }}</h3>
        <p>整场 {{ removal.details.count }} 帧，共 {{ removal.details.parts }} 卷。将从历史移除，并把本程序的原始分卷移到同级 .removed 目录。导出和外部文件留在原处。</p>
        <p class="hint">{{ removal.details.path }}</p>
        <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
        <footer>
          <button class="secondary" autofocus :disabled="pending" @click="confirm?.close()">取消</button>
          <button class="secondary warning" :disabled="pending" @click="remove">确认删除整场</button>
        </footer>
      </template>
    </dialog>
  </section>
</template>

<style scoped>
.library { margin-top: .8rem; overflow-wrap: anywhere; }
form { display: grid; grid-template-columns: minmax(10rem, 1fr) repeat(3, minmax(5rem, 1fr)) auto auto auto; align-items: end; gap: .6rem; }
label { display: grid; gap: .25rem; font-size: .88rem; color: var(--muted); }
input { min-width: 0; width: 100%; color: var(--ink); }
.list { margin-top: .6rem; max-height: 11rem; overflow: auto; border: 1px solid var(--line); border-radius: .75rem; }
.list h3 { padding: .3rem .75rem; font-size: .84rem; background: var(--sidebar); color: var(--muted); }
.entry { display: flex; align-items: center; }
.entry > button:first-child { flex: 1; text-align: left; font-size: .86rem; flex-wrap: wrap; justify-content: space-between; font-weight: 400; }
.entry [aria-pressed=true] { background: var(--tint); color: var(--accent); }
dialog { width: min(32rem, 92vw); }
dialog h3, p { margin-top: .75rem; line-height: 1.55; }
@media (max-width: 1000px) { form { grid-template-columns: repeat(4, minmax(0, 1fr)); } }
</style>
