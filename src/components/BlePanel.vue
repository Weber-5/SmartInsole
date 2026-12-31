<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Bluetooth, RefreshCw } from '@lucide/vue'
import { active, deviceLabel, scanning, useBleCommand, type Overview } from '../ble'
import BleLink from './BleLink.vue'

const props = defineProps<{ overview: Overview }>()
const { send, problem, pending } = useBleCommand()
const selected = ref('')
const scan = computed(() => props.overview.scan)
const open = computed(() => props.overview.links.filter(active))
const found = computed(() => scan.value.devices.filter((item) =>
  !props.overview.links.some((s) => s.device.id === item.id),
))
const target = computed(() => found.value.find((item) => item.id === selected.value))
const phases = {
  idle: '等待扫描', starting: '正在检查蓝牙…', scanning: '正在扫描…', cancelling: '正在取消…',
  cancelled: '已取消扫描', complete: '扫描完成', failed: '扫描失败',
}
watch(() => scan.value.id, () => { selected.value = '' })
watch(() => target.value?.id, (id) => { if (!id) selected.value = '' })
</script>

<template>
  <section aria-label="蓝牙设备" class="bluetooth">
    <div class="row">
      <h2>附近设备</h2>
      <div class="inline">
        <button v-if="open.length" class="secondary" :disabled="pending"
          @click="send({ type: 'disconnectAll' })">全部断开</button>
        <button v-if="scanning(overview) && scan.id" class="secondary"
          :disabled="pending || scan.phase === 'cancelling'"
          @click="send({ type: 'cancelScan', scanId: scan.id })">取消扫描</button>
        <button v-else class="primary" :disabled="pending || open.length === 2" @click="send({ type: 'scan' })">
          <RefreshCw aria-hidden="true" />扫描设备
        </button>
      </div>
    </div>
    <div class="row selection">
      <Bluetooth aria-hidden="true" />
      <select aria-label="选择蓝牙设备" v-model="selected" :disabled="!found.length || open.length === 2">
        <option disabled value="">{{ found.length ? '按名称和标识选择' : '暂无可选设备' }}</option>
        <option v-for="item in found" :key="item.id" :value="item.id">
          {{ deviceLabel(item) }} · {{ item.rssi }} dBm{{ item.hint ? ' · FFE0 候选' : '' }}
        </option>
      </select>
      <button class="secondary" :disabled="!target || pending || open.length === 2"
        @click="send({ type: 'connect', deviceId: selected })">连接设备</button>
    </div>
    <div class="row scan-info">
      <p role="status" aria-label="扫描状态" class="hint">
        {{ phases[scan.phase] }}<template v-if="scan.phase !== 'idle'"> · 发现 {{ scan.devices.length }} 个设备</template>
        <template v-if="scan.limited"> · 仅列出前 128 个</template>
        <template v-if="scan.phase === 'idle' || scan.phase === 'scanning'"> · 每次 12 秒</template>
      </p>
      <p v-if="scan.problem || problem" class="warning" role="alert">{{ problem || scan.problem }}</p>
      <p v-else-if="scan.phase === 'complete' && !scan.devices.length" class="hint">
        未发现设备。请检查鞋垫供电、直连支持及接收器占用情况。
      </p>
    </div>
  </section>
  <BleLink v-for="link in overview.links" :key="link.epoch" :link="link" />
</template>

<style scoped>
.bluetooth { padding-block: var(--gap); min-width: 0; }
.selection { gap: 14px; margin: 16px 0 10px; }
.selection .lucide { color: var(--accent); width: 24px; height: 24px; }
.scan-info { flex-wrap: wrap; }
</style>
