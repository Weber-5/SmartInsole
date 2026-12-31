<script setup lang="ts">
import { computed } from 'vue'
import { sides } from '../native'
import { formatReading as format, localTime } from '../preview'
import type { SerialSummary } from '../serial'

const props = defineProps<{ summary: SerialSummary }>()
const diagnosticOnly = computed(() => !!props.summary.conflict)
const rows = computed(() => props.summary.sides.map((item, index) => ({
  ...item,
  label: diagnosticOnly.value ? item.wireLabel + ' 报文' : sides[index]!.label,
  signal: diagnosticOnly.value ? item.diagnostic : item.latest,
})))
</script>

<template>
  <section class="readings" aria-label="双足原始量诊断">
    <div class="row info">
      <h3>{{ diagnosticOnly ? '串口报文 · 仅供诊断' : '双足原始量诊断' }}</h3>
      <span class="hint">连接提示 {{ summary.notices }} · 调频回复 {{ summary.replies }} · 异常 {{ summary.invalid }}</span>
    </div>
    <p v-if="summary.conflict" class="warning" role="alert">{{ summary.conflict }}</p>
    <p v-if="summary.lastError" class="warning" role="status">最近异常 · {{ summary.lastError }}</p>
    <div class="stats">
      <section v-for="(item, index) in rows" :key="index" :aria-label="item.label + '诊断'">
        <div class="row">
          <strong :class="sides[index]!.id">{{ item.label }}</strong>
          <span v-if="item.interrupted" class="warning">已中断</span>
          <span v-else-if="!item.signal" class="muted">等待数据</span>
          <span v-else>{{ item.count }} 帧</span>
          <span class="battery">电池 {{ format(item.signal?.batteryV, 2) }} V</span>
        </div>
        <p class="hint">
          接收 {{ item.frequencyHz === null ? '—' : format(item.frequencyHz, 1) + ' Hz' }}
          · 最近 {{ item.lastRxMs ? localTime(item.lastRxMs) : '—' }}
          <template v-if="item.interrupted"> · 累计 {{ item.count }} 帧</template>
        </p>
      </section>
    </div>
    <div class="data-table">
      <table aria-label="FSR 原始电压（V）">
        <thead>
          <tr><th scope="col">电压 (V)</th><th v-for="n in 6" :key="n" scope="col">FSR{{ n - 1 }}</th></tr>
        </thead>
        <tbody>
          <tr v-for="(item, index) in rows" :key="index">
            <th scope="row" :class="sides[index]!.id">{{ item.label }}</th>
            <td v-for="n in 6" :key="n">{{ format(item.signal?.fsrV[n - 1]) }}</td>
          </tr>
        </tbody>
      </table>
      <table aria-label="六轴原始信号">
        <thead>
          <tr><th scope="col">IMU</th>
            <th v-for="axis in ['X','Y','Z']" :key="axis" scope="col">A{{ axis }} (g)</th>
            <th v-for="axis in ['X','Y','Z']" :key="axis" scope="col">G{{ axis }} (°/s)</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="(item, index) in rows" :key="index">
            <th scope="row" :class="sides[index]!.id">{{ item.label }}</th>
            <td v-for="n in 3" :key="'a' + n">{{ format(item.signal?.accelerationG[n - 1]) }}</td>
            <td v-for="n in 3" :key="'g' + n">{{ format(item.signal?.gyroDps[n - 1]) }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.readings { min-width: 0; font-variant-numeric: tabular-nums; padding-block: 18px; }
.info { flex-wrap: wrap; margin-bottom: 12px; }
.stats { display: grid; grid-template-columns: 1fr 1fr; gap: 2rem; margin-block: 16px; }
.stats section + section { border-left: 1px solid var(--line); padding-left: 1.5rem; }
.stats .hint { margin-top: 6px; }
.stats .row { flex-wrap: wrap; }
.row .warning { padding: 0; }
.data-table { overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-size: .94rem; margin-bottom: 16px; }
th, td { padding: 9px 5px; width: calc(100% / 7); text-align: center; white-space: nowrap; }
th { font-size: .92rem; font-weight: 600; }
thead { background: var(--soft); }
thead th:first-child { border-radius: 8px 0 0 8px; }
thead th:last-child { border-radius: 0 8px 8px 0; }
tbody tr + tr { border-top: 1px solid var(--line); }
@media (max-width: 1050px) {
  .stats { gap: 12px; }
  .stats section + section { padding-left: 12px; }
  th, td { font-size: .9rem; padding-inline: 3px; }
}
</style>
