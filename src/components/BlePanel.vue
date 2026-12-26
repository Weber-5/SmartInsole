<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Bluetooth, FolderOpen, RefreshCw } from '@lucide/vue'
import { active, deviceLabel, scanning, useBleCommand, type Overview } from '../ble'
import BleLink from './BleLink.vue'
import BleInspector from './BleInspector.vue'

const props = defineProps<{ overview: Overview }>()
const { send, problem, pending } = useBleCommand()
const selected = ref('')
const scan = computed(() => props.overview.scan)
const open = computed(() => props.overview.links.filter(active))
const busy = computed(() => open.value.some((s) => s.recording || s.saving))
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
        <button v-if="open.length" class="secondary" :disabled="pending || busy"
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
        <option disabled value="">{{ found.length ? '按广播名和标识选择设备' : '暂无可选设备' }}</option>
        <option v-for="item in found" :key="item.id" :value="item.id">
          {{ deviceLabel(item) }} · {{ item.rssi }} dBm{{ item.hint ? ' · FFE0 候选' : '' }}
        </option>
      </select>
      <button class="secondary" :disabled="!target || pending || open.length === 2"
        @click="send({ type: 'connect', deviceId: selected })">连接设备</button>
    </div>
    <p role="status" aria-label="扫描状态" class="hint">
      {{ phases[scan.phase] }}<template v-if="scan.phase !== 'idle'"> · 发现 {{ scan.devices.length }} 个设备</template>
      <template v-if="scan.limited"> · 仅列出前 128 个</template>
    </p>
    <p v-if="scan.problem || problem" class="warning" role="alert">{{ problem || scan.problem }}</p>
    <p v-else-if="scan.phase === 'complete' && !scan.devices.length" class="hint">
      未发现设备。请检查鞋垫供电、直连支持情况及是否已被接收器占用，再扫描。
    </p>
    <p v-else class="hint">一次扫描持续 12 秒。只连接已辨认的鞋垫，广播名和扫描顺序不能确定足侧。</p>
  </section>
  <BleLink v-for="link in overview.links" :key="link.epoch" :link="link"
    :taken="open.find((item) => item.epoch !== link.epoch)?.side ?? null" />
  <section class="samples" aria-labelledby="samples-title">
    <div class="row">
      <h2 id="samples-title">本地诊断留样</h2>
      <div class="inline">
        <BleInspector />
        <button v-if="overview.recent.length" class="secondary" @click="send({ type: 'showDirectory' })">
          <FolderOpen aria-hidden="true" />打开留样目录
        </button>
      </div>
    </div>
    <div v-for="item in overview.recent" :key="item.id" class="receipt" role="status">
      <strong :class="item.side">
        {{ item.side === 'left' ? '左脚' : '右脚' }}（待核验） · {{ item.verified ? item.complete ? '已保存并回读' : '已保留不完整片段' : '文件未确认' }}
      </strong>
      <span class="hint">{{ item.notifications }} 条通知 · {{ item.bytes }} 字节 · {{ item.marks }} 个标记</span>
      <code>{{ item.file }}</code>
      <p class="hint">来源 {{ item.source.slice(0, 8) }} · 代次 {{ item.epoch.slice(0, 8) }} · {{ item.detail }}</p>
    </div>
    <p class="hint path">留样位置 <span>{{ overview.directory }}</span></p>
    <details>
      <summary>如何核对原始通知与六点留样</summary>
      <ol>
        <li>一次先给一只鞋垫上电。扫描后按名称和标识选择，点「连接设备」。</li>
        <li>选择实际发现的通知或指示特征，点「订阅通知」。FFE0 / FFE1 只是候选。检查原始通知预览中时间和字节数是否持续变化。</li>
        <li>按实物选待核验足侧，记录硬件、固件版本，未知可留空。保持空载，点「开始本地留样」。</li>
        <li>从足跟到前掌固定一套实物顺序，按下和松开时点对应标记，每个状态保持数秒。动作序号不代表压力通道号。</li>
        <li>第六次松开后再等待数秒，点「停止并保存」。确认文件回读结果。换脚、重连和双脚同时连接时分别核对来源和代次。</li>
      </ol>
    </details>
    <p class="hint">仅保存在本机，不写入正式试次。请勿公开原始文件或蓝牙地址。</p>
  </section>
</template>

<style scoped>
.bluetooth, .samples { padding-block: var(--gap); min-width: 0; }
.selection { gap: 14px; margin: 16px 0 10px; }
.selection .lucide { color: var(--accent); width: 24px; height: 24px; }
.samples { border-top: 1px solid var(--line); }
.hint + .hint { margin-top: 4px; }
.path { margin: 14px 0; }
.path span, code { user-select: all; color: var(--ink); overflow-wrap: anywhere; }
.receipt { display: flex; flex-wrap: wrap; gap: 6px 18px; padding: 14px 0; border-bottom: 1px solid var(--line); }
.receipt code, .receipt p { width: 100%; }
.receipt code { font-size: .94rem; }
ol { padding-left: 1.6em; color: var(--muted); font-size: .95rem; line-height: 1.85; }
details { margin: 12px 0; }
</style>
