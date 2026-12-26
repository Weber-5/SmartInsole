<script setup lang="ts">
import { ref } from 'vue'
import { X } from '@lucide/vue'
import FootChecks from '../components/FootChecks.vue'
import CalibrationPanel from '../components/CalibrationPanel.vue'
import SideStatus from '../components/SideStatus.vue'
import SerialPanel from '../components/SerialPanel.vue'
import BlePanel from '../components/BlePanel.vue'
import type { Snapshot } from '../native'
import type { SerialStatus } from '../serial'
import type { Overview, Transport } from '../ble'
import insole from '../assets/wear.png'
const checks = ref<HTMLDialogElement>()
const calibration = ref<HTMLDialogElement>()
defineProps<{
  snapshot: Snapshot
  serial: SerialStatus | null | undefined
  ble: Overview | undefined
  transport: Transport
  diagnosing: boolean
  recording: boolean
}>()
</script>

<template>
  <div class="device-overview" :class="{ compact: diagnosing || (transport === 'ble' && ble?.links.length) }">
    <img :src="insole" alt="Smartsole 鞋垫与传感器模块试装示意" />
    <section aria-labelledby="device-title">
      <div class="row">
        <h2 id="device-title">鞋垫设备</h2>
        <div class="inline actions">
          <button class="secondary" @click="checks?.showModal()">足侧与通道核验</button>
          <button class="secondary" @click="calibration?.showModal()">归零与校准</button>
        </div>
      </div>
      <SideStatus :snapshot="snapshot" :links="transport === 'ble' ? ble?.links ?? [] : []"
        :serial="transport === 'serial' ? serial : null" detailed />
    </section>
  </div>
  <dialog ref="checks" aria-labelledby="check-title">
    <header class="row">
      <h2 id="check-title">足侧与通道核验</h2>
      <button class="icon-button" aria-label="关闭核验" @click="checks?.close()"><X aria-hidden="true" /></button>
    </header>
    <FootChecks :key="transport" :serial="serial" :ble="ble" :transport="transport" />
  </dialog>
  <dialog ref="calibration" aria-labelledby="calibration-title">
    <header class="row">
      <h2 id="calibration-title">压力归零与 IMU 校准</h2>
      <button class="icon-button" aria-label="关闭校准" @click="calibration?.close()"><X aria-hidden="true" /></button>
    </header>
    <CalibrationPanel :key="transport" :serial="serial" :ble="ble" :transport="transport" />
  </dialog>
  <SerialPanel v-if="transport === 'serial'" :status="serial" :directory="ble?.directory ?? ''" :recording="recording" />
  <BlePanel v-else-if="ble" :overview="ble" />
  <p v-else role="status">正在读取蓝牙状态…</p>
</template>

<style scoped>
.device-overview {
  display: grid;
  grid-template-columns: 1.14fr 1fr;
  align-items: center;
  gap: var(--gap);
  padding-block: var(--gap);
  border-bottom: 1px solid var(--line);
}
img { width: 100%; height: clamp(135px, 24vh, 250px); object-fit: contain; border-radius: 16px; background: #f1f4f7; }
.device-overview section { border-left: 1px solid var(--line); padding-left: var(--gap); }
dialog { width: min(1120px, 96vw); max-height: 94vh; padding: 1.2rem 1.6rem; }
.row, .actions { flex-wrap: wrap; }
.compact { padding-block: 10px; }
.compact img { height: 132px; }
.compact h2 { font-size: 1rem; margin-bottom: 0; }
</style>
