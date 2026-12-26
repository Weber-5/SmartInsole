<script setup lang="ts">
import { computed, ref, shallowRef } from 'vue'
import { FolderSearch } from '@lucide/vue'
import { errorMessage } from '../native'
import { scanRecovery, repairIndex, copyTrial, type TrialItem } from '../trial'

const props = defineProps<{ item?: TrialItem | undefined }>()
const emit = defineEmits<{ updated: [id: string, message: string] }>()
const dialog = ref<HTMLDialogElement>()
const scan = shallowRef<Awaited<ReturnType<typeof scanRecovery>>>()
const summary = computed(() => scan.value?.summary)
const pending = ref('')
const problem = ref('')
const states = { ready: '索引可读', missing: '索引缺失', damaged: '索引待修复' }

function open() {
  scan.value = null
  problem.value = ''
  dialog.value?.showModal()
}

async function inspect(custom: boolean) {
  problem.value = ''
  scan.value = null
  pending.value = '正在核对目录、分卷与最后提交位置…'
  try { scan.value = await scanRecovery(custom) }
  catch (e) { problem.value = errorMessage(e) }
  finally { pending.value = '' }
}

async function apply() {
  if (!scan.value || pending.value) return
  pending.value = '正在复核并恢复索引…'
  problem.value = ''
  try {
    const result = await repairIndex(scan.value.token)
    const backup = result.backup ? '。旧索引已备份到 ' + result.backup : ''
    dialog.value?.close()
    emit('updated', result.recent, '已恢复 ' + result.repaired + ' 条索引' + backup)
  } catch (e) {
    problem.value = errorMessage(e)
    scan.value = null
  } finally { pending.value = '' }
}

async function copy() {
  if (!props.item || pending.value) return
  const id = props.item.id
  problem.value = ''
  pending.value = '等待选择目录或正在核对副本…'
  try {
    const result = await copyTrial(id)
    if (!result) return
    dialog.value?.close()
    emit('updated', id, '已核对 ' + result.count + ' 帧，原件保留。当前试次位置为 ' + result.path)
  } catch (e) { problem.value = errorMessage(e) }
  finally { pending.value = '' }
}
</script>

<template>
  <button type="button" class="link" @click="open"><FolderSearch />恢复记录</button>
  <dialog ref="dialog" aria-label="恢复历史记录" @cancel="pending && $event.preventDefault()">
    <h2>恢复历史记录</h2>
    <p>找不到已保存的试次时，先检查保存目录。只读核对后，由你决定是否修复索引。</p>
    <div class="inline">
      <button type="button" class="secondary" :disabled="!!pending" @click="inspect(false)">检查默认目录</button>
      <button type="button" class="secondary" :disabled="!!pending" @click="inspect(true)">检查其他目录</button>
    </div>
    <template v-if="summary">
      <p class="hint">{{ summary.path }}</p>
      <p role="status">{{ states[summary.status] }} · 待恢复 {{ summary.pending }} 条（未完成 {{ summary.incomplete }} 条） · 已收录 {{ summary.known }} 条 · 跳过 {{ summary.skipped }} 条</p>
      <p v-if="summary.status === 'damaged'" class="warning">确认后先备份原索引及相关日志，再用本次核对通过的记录重建。其他保存目录需分别检查。</p>
      <p v-if="summary.skipped" class="hint">已跳过无法核对、仍在写入、编号冲突或已有其他副本的记录。原文件保留。</p>
      <ul v-if="summary.pending">
        <li v-for="(row, i) in summary.items" :key="i">
          {{ row.subject }} · {{ row.activity }} · 试次 {{ row.number }} · {{ row.count }} 帧
          <span v-if="row.incomplete" class="warning"> · 未完成，仅恢复已提交部分</span>
        </li>
      </ul>
    </template>
    <section v-else-if="item?.info && !pending">
      <h3>为当前试次更换目录</h3>
      <p class="hint">{{ item.subject }} · {{ item.activity }} · 试次 {{ item.number }}。逐行核对后，历史记录会使用新副本。原件保留，未完成状态不变。</p>
      <button type="button" class="secondary" @click="copy">选择目录并复制</button>
    </section>
    <p v-if="pending" role="status">{{ pending }}</p>
    <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
    <footer>
      <button type="button" class="secondary" :disabled="!!pending" @click="dialog?.close()">关闭</button>
      <button v-if="summary?.pending" class="primary" :disabled="!!pending" @click="apply">确认修复索引</button>
    </footer>
  </dialog>
</template>

<style scoped>
dialog { width: min(36rem, 92vw); overflow-wrap: anywhere; }
p, ul { margin: .85rem 0; line-height: 1.55; }
ul { max-height: 11rem; overflow: auto; padding-left: 1.5rem; }
section { margin-top: 1.25rem; padding-top: 1rem; border-top: 1px solid var(--line); }
</style>
