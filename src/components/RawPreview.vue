<script setup lang="ts">
import { ref } from 'vue'
import { localTime, type Diagnostic } from '../preview'

defineProps<{ source: string; epoch: string; data: Diagnostic; bluetooth?: boolean }>()
defineEmits<{ visibility: [visible: boolean] }>()
const hex = ref(false)
const kinds = {
  fragment: '片段', notice: '连接提示', unverified: '原始数据', mixed: '混合数据',
}
function display(bytes: number[]) {
  if (hex.value) return bytes.map((b) => b.toString(16).padStart(2, '0').toUpperCase()).join(' ')
  return bytes.map((b) => {
    if (b === 13) return '\\r'
    if (b === 10) return '\\n'
    if (b === 92) return '\\\\'
    return b >= 32 && b < 127 ? String.fromCharCode(b) : '\\x' + b.toString(16).padStart(2, '0')
  }).join('')
}
</script>

<template>
  <section class="raw" :aria-label="source + (bluetooth ? ' 原始通知预览' : ' 原始字节预览')">
    <div class="row">
      <h3>{{ source }} · {{ bluetooth ? '原始通知预览' : '原始字节' }}</h3>
      <div class="inline">
        <button v-if="data.visible" class="secondary" :aria-pressed="hex" @click="hex = !hex">
          {{ hex ? '显示文本' : '显示十六进制' }}
        </button>
        <button class="secondary" @click="$emit('visibility', !data.visible)">
          {{ data.visible ? '关闭预览' : '打开预览' }}
        </button>
      </div>
    </div>
    <div class="metrics hint">
      <span :title="epoch">连接代次 {{ epoch.slice(0, 8) }}</span>
      <span>{{ data.totalBlocks }} {{ bluetooth ? '条通知' : '块' }} · {{ data.totalBytes }} 字节</span>
      <span v-if="!bluetooth">连接提示 {{ data.notices }} 条</span>
      <span v-if="data.lastRxMs">最近接收 {{ localTime(data.lastRxMs) }}</span>
    </div>
    <p v-if="data.signal === 'interrupted' || data.signal === 'noPayload'" class="warning" role="status">
      {{ data.signal === 'interrupted' ? '数据中断' : '未收到数据' }}
    </p>
    <template v-if="data.visible && data.blocks.length">
      <div class="scroll" tabindex="0" aria-label="最近接收块">
        <table>
          <thead>
            <tr><th>{{ bluetooth ? '通知序号' : '块号' }}</th><th>主机接收时间</th><th>长度 (B)</th><th>类型</th><th>{{ hex ? '十六进制' : '转义文本' }}</th></tr>
          </thead>
          <tbody>
            <tr v-for="block in data.blocks" :key="block.number">
              <td>{{ block.number }}</td>
              <td :title="'距本次读取开始 ' + block.rxNs + ' ns'">{{ localTime(block.unixMs) }}</td>
              <td>{{ block.length }}</td>
              <td>{{ kinds[block.kind] }}</td>
              <td><code>{{ display(block.bytes) }}{{ block.bytes.length < block.length ? ' …' : '' }}</code></td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>
  </section>
</template>

<style scoped>
.raw { margin-top: 16px; border-top: 1px solid var(--line); padding-block: 16px; min-width: 0; }
.row, .metrics { flex-wrap: wrap; }
.metrics { display: flex; gap: 4px 20px; margin-block: 10px; }
.scroll { margin: 14px 0 8px; max-height: 260px; overflow: auto; }
table { width: 100%; border-collapse: collapse; text-align: left; font-size: .86rem; font-variant-numeric: tabular-nums; }
th { background: var(--soft); position: sticky; top: 0; font-weight: 600; }
th, td { padding: 8px 10px; white-space: nowrap; vertical-align: top; }
td { border-bottom: 1px solid var(--line); }
td:last-child { white-space: pre-wrap; overflow-wrap: anywhere; min-width: 160px; width: 60%; }
code { font-family: Consolas, monospace; user-select: text; }
</style>
