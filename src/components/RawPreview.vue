<script setup lang="ts">
import { ref } from 'vue'
import { localTime, type Diagnostic } from '../preview'

defineProps<{ source: string; epoch: string; data: Diagnostic; bluetooth?: boolean }>()
defineEmits<{ visibility: [visible: boolean] }>()
const hex = ref(false)
const kinds = {
  fragment: '片段', notice: '连接提示', unverified: '待核验', mixed: '提示与待核验数据',
}
const signal = {
  waiting: '已连接，等待数据。请确认鞋垫已供电。',
  noPayload: '已等待 5 秒，仍无可辨认的负载。请检查供电、配对和连接参数，再重连。',
  unverified: '已收到原始字节。各脚有效行和异常请查看双足诊断。',
  interrupted: '数据中断超过 5 秒。请检查电源和连接，必要时断开后重连。',
}
const bleSignal = {
  waiting: '已订阅，等待原始通知。请确认鞋垫已供电。',
  noPayload: '已等待 5 秒，尚无非空通知。请核对设备是否允许直连，或取消订阅后换一个特征。',
  unverified: '正在接收原始通知。有效帧与实物确认请查看「足侧与通道核验」。',
  interrupted: '已超过 5 秒没有非空通知。请检查电源和连接，必要时重新订阅。',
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
    <p :class="data.signal === 'interrupted' || data.signal === 'noPayload' ? 'warning' : 'hint'" role="status">
      {{ bluetooth ? bleSignal[data.signal] : signal[data.signal] }}
    </p>
    <p v-if="!data.visible" class="hint">预览已清空。连接保持，重新打开后仅显示新到达的数据。</p>
    <template v-else-if="data.blocks.length">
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
      <p class="hint" v-if="bluetooth">预览最近 24 条通知，每条最多显示 256 字节。留样保留完整字节。通知边界不代表采样帧。</p>
      <p class="hint" v-else>仅展示最近 24 块，每块最多 256 字节。长度为实际字节数。留样保留完整块，关闭预览不影响留样。</p>
    </template>
  </section>
</template>

<style scoped>
.raw { margin-top: 16px; border-top: 1px solid var(--line); padding-block: 16px; min-width: 0; }
.row, .metrics { flex-wrap: wrap; }
.metrics { display: flex; gap: 4px 20px; margin-block: 10px; }
p + p { margin-top: 8px; }
.scroll { margin: 14px 0 8px; max-height: 260px; overflow: auto; }
table { width: 100%; border-collapse: collapse; text-align: left; font-size: .86rem; font-variant-numeric: tabular-nums; }
th { background: var(--soft); position: sticky; top: 0; font-weight: 600; }
th, td { padding: 8px 10px; white-space: nowrap; vertical-align: top; }
td { border-bottom: 1px solid var(--line); }
td:last-child { white-space: pre-wrap; overflow-wrap: anywhere; min-width: 160px; width: 60%; }
code { font-family: Consolas, monospace; user-select: text; }
</style>
