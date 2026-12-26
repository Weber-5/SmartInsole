<script setup lang="ts">
import { computed, ref } from 'vue'
import { Flag, Pencil, X } from '@lucide/vue'
import { errorMessage } from '../native'
import { annotate, causeName, footName, type TrialEvent, type TrialGap } from '../trial'

const props = defineProps<{ id: string; events: TrialEvent[]; durationMs: number | null; live?: boolean; gaps?: TrialGap[]; cursor?: string }>()
const emit = defineEmits<{ saved: []; locate: [event: TrialEvent] }>()
const labels = { start: '开始', mark: '标记', pause: '暂停', resume: '继续', lost: '中断', restored: '恢复', delay: '延迟', end: '结束' }
const editor = ref<HTMLDialogElement>()
const current = ref<TrialEvent>()
const note = ref('')
const pending = ref(false)
const problem = ref('')
const at = (event: TrialEvent) => Number(event.atNs) / 1e6
const position = (event: TrialEvent) => Math.min(1000, at(event) / (props.durationMs || 1) * 1000)
const steps = computed(() => {
  let number = 0
  return props.events.map((e, index) => {
    const next = e.kind === 'pause' ? props.events.slice(index + 1).find((step) => step.kind === 'resume' || step.kind === 'end') : null
    const pause = next ? at(next) - at(e) : null
    return { event: e, pause, label: e.kind === 'mark' ? '标记 ' + ++number : labels[e.kind] }
  })
})
const last = computed(() => props.events.at(-1))

function edit(event: TrialEvent) {
  current.value = event
  note.value = event.note
  problem.value = ''
  editor.value?.showModal()
}

async function save() {
  if (pending.value || !current.value) return
  pending.value = true
  problem.value = ''
  try {
    await annotate(props.id, current.value.id, note.value)
    editor.value?.close()
    emit('saved')
  } catch (e) {
    problem.value = errorMessage(e)
  } finally {
    pending.value = false
  }
}
</script>

<template>
  <section class="timeline" aria-label="试次时间轴">
    <template v-if="!live">
      <div class="row">
        <h3>试次时间轴</h3>
        <span class="hint">有效采集 · <span class="pause">暂停</span> · <span class="mark">人工标记</span></span>
      </div>
      <svg v-if="durationMs" viewBox="0 0 1000 24" preserveAspectRatio="none" aria-label="采集及暂停区间" role="img">
        <rect y="7" width="1000" height="10" fill="var(--right)" rx="4" />
        <template v-for="{ event: e, pause } in steps" :key="e.id">
          <rect v-if="pause !== null" :x="position(e)" y="7" height="10"
            :width="Math.max(2, pause / durationMs * 1000)" fill="var(--warning)" />
          <line v-if="e.kind === 'mark'" :x1="position(e)" :x2="position(e)" y1="0" y2="24" stroke="var(--accent)" stroke-width="4" />
        </template>
        <rect v-for="gap in gaps" :key="gap.id" :x="Number(gap.fromNs) / 1e6 / durationMs * 1000" :y="gap.side === 'L' ? 1 : 18"
          :width="Math.max(2, ((gap.untilNs ? Number(gap.untilNs) / 1e6 : durationMs) - Number(gap.fromNs) / 1e6) / durationMs * 1000)"
          height="5" fill="var(--warning)" />
        <line v-if="cursor" :x1="Number(cursor) / 1e6 / durationMs * 1000" :x2="Number(cursor) / 1e6 / durationMs * 1000"
          y1="0" y2="24" stroke="var(--ink)" stroke-width="2" />
      </svg>
      <p v-for="gap in gaps" :key="gap.id" class="hint">
        {{ footName(gap.side) }}{{ causeName[gap.cause] }} · {{ (Number(gap.fromNs) / 1e9).toFixed(3) }} s 至
        {{ gap.untilNs ? (Number(gap.untilNs) / 1e9).toFixed(3) + ' s' : '未恢复' }}
        {{ gap.estimated ? '（按接收时间估计）' : '' }} · 缺失帧数 {{ gap.missing ?? '未知' }}
      </p>
      <p v-if="last && last.boundaryDrops.some(Boolean)" class="hint">边界处跳过的跨段及迟到帧　左 {{ last.boundaryDrops[0] }} · 右 {{ last.boundaryDrops[1] }}</p>
    </template>
    <div class="events" tabindex="0">
      <div v-for="{ event: e, pause, label } in steps" :key="e.id" class="event" :class="e.kind">
        <strong>{{ e.side ? footName(e.side) : '' }}{{ label }}</strong>
        <span>{{ (at(e) / 1000).toFixed(3) }} s</span>
        <span class="hint">第 {{ e.segment }} 段 · 接纳 {{ e.acceptNo }} · 已收 {{ e.afterRecord }} 帧</span>
        <span class="text">{{ pause === null ? e.note : '持续 ' + (pause / 1000).toFixed(3) + ' s' }}</span>
        <button v-if="e.kind === 'mark'" class="link" @click="edit(e)"><Pencil />{{ e.note ? '编辑备注' : '补备注' }}</button>
        <button v-if="!live" class="link" @click="emit('locate', e)">定位</button>
      </div>
    </div>
    <dialog ref="editor" aria-labelledby="marker-title" @cancel="pending && $event.preventDefault()">
      <form @submit.prevent="save">
        <header class="row">
          <h2 id="marker-title">标记备注</h2>
          <button type="button" class="icon-button" aria-label="关闭备注" :disabled="pending" @click="editor?.close()"><X /></button>
        </header>
        <p v-if="current" class="hint inline"><Flag />{{ (at(current) / 1000).toFixed(3) }} s · 修改备注保留原标记时间</p>
        <textarea v-model="note" aria-label="备注内容" rows="4" maxlength="1000" placeholder="动作起点、转身、结束或其他说明" autofocus />
        <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
        <footer>
          <button type="button" class="secondary" :disabled="pending" @click="editor?.close()">取消</button>
          <button class="primary" :disabled="pending">保存备注</button>
        </footer>
      </form>
    </dialog>
  </section>
</template>

<style scoped>
.timeline { margin-top: .85rem; }
.row { flex-wrap: wrap; }
svg[role=img] { display: block; width: 100%; height: 24px; margin: .5rem 0; }
.events { max-height: 12rem; overflow: auto; font-size: .9rem; font-variant-numeric: tabular-nums; }
.event { display: flex; align-items: center; gap: .85rem; flex-wrap: wrap; border-top: 1px solid var(--line); min-height: 2.4rem; padding: .2rem 0; }
.event strong { min-width: 3.4rem; }
.text { flex: 1; min-width: 4rem; white-space: pre-wrap; overflow-wrap: anywhere; }
.event button { min-height: 1.9rem; padding: .2rem; }
.lost, .delay, .pause { color: var(--warning); }
.mark { color: var(--accent); }
dialog { width: min(30rem, 90vw); }
dialog .hint { margin-block: .85rem; }
</style>
