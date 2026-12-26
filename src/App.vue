<script setup lang="ts">
import { computed, onMounted, ref, shallowRef, watch, watchEffect } from 'vue'
import { Activity, Box, Clock, Footprints, Plus, Power, Settings as Gear, SlidersHorizontal } from '@lucide/vue'
import { closeWindow, errorMessage, getSnapshot, sides, type Settings, type Snapshot } from './native'
import { footStatus } from './binding'
import { liveFeet } from './monitor'
import { preferences as options } from './preferences'
import { isSampling, listPorts, serialAction, useSerial } from './serial'
import { active, scanning, useBle, type Transport } from './ble'
import MonitorView from './views/MonitorView.vue'
import DevicesView from './views/DevicesView.vue'
import FootChecks from './components/FootChecks.vue'
import LayoutDialog from './components/LayoutDialog.vue'
import SignalBoard from './components/SignalBoard.vue'
import SettingsDialog from './components/SettingsDialog.vue'
import TrialBar from './components/TrialBar.vue'
import TrialDialog from './components/TrialDialog.vue'
import TrialReview from './views/TrialReview.vue'
import { isActive, phaseName, useTrial, type TrialIdentity } from './trial'
import logoLight from './assets/Smartsole-light.svg'
import logoDark from './assets/Smartsole-dark.svg'

const workspaces = {
  monitor: { title: '实时监测', icon: Activity },
  gait: { title: '步态分析', icon: Footprints },
  imu: { title: 'IMU 姿态', icon: Box },
  history: { title: '历史记录', icon: Clock },
  devices: { title: '设备管理', icon: SlidersHorizontal },
}
const empty = {
  gait: ['暂无步态数据', '分析步态周期需要连续、有效的足底压力记录。'],
  imu: ['等待惯性数据', '连接鞋垫并完成静止校准后，才能估计足部相对姿态。'],
} as const

const current = ref<keyof typeof workspaces>('monitor')
const page = computed(() => workspaces[current.value])
const main = ref<HTMLElement>()
watch(current, () => main.value?.scrollTo(0, 0))
const snapshot = shallowRef<Snapshot>()
const preferences = ref<InstanceType<typeof SettingsDialog>>()
const trialDialog = ref<InstanceType<typeof TrialDialog>>()
const layoutDialog = ref<InstanceType<typeof LayoutDialog>>()
const resume = ref(false)
const reviewId = ref<string>()
const { state: trial, problem: trialError, subscribe: refreshTrial } = useTrial()
const recording = computed(() => isActive(trial.value))
function newTrial(previous?: TrialIdentity, repeatId?: string) {
  if (recording.value) return
  void trialDialog.value?.open(previous, repeatId, resume.value && !previous)
  resume.value = false
}
const problem = ref('')
const basicGraphics = ref(false)
const { state: serial, problem: serialError, subscribe: refreshSerial } = useSerial()
const { state: ble, problem: bleError, subscribe: refreshBle } = useBle()
const transport = ref<Transport>('serial')
const openLinks = computed(() => ble.value?.links.filter(active) ?? [])
const sampling = computed(() => openLinks.value.some((s) => s.recording || s.saving))
const serialSampling = computed(() => isSampling(serial.value))
const diagnosing = computed(() => serial.value?.phase === 'connected' || openLinks.value.length > 0)
const monitorTransport = computed(() => {
  if (recording.value && trial.value) {
    for (const input of trial.value.draft.inputs) {
      if (!input) continue
      if (serial.value?.readings?.sides.some((s) => s.check.receipt === input.receipt)) return 'serial'
      if (openLinks.value.some((l) => l.readings?.sides.some((s) => s.check.receipt === input.receipt))) return 'ble'
    }
  }
  const subscribed = openLinks.value.some((link) => link.phase === 'subscribed')
  if (serial.value?.phase === 'connected') return subscribed ? transport.value : 'serial'
  if (subscribed) return 'ble'
})
const feet = computed(() => sides.map((s) => monitorTransport.value === 'ble'
  ? footStatus(s, null, ble.value?.links) : footStatus(s, serial.value)))
const signals = computed(() => liveFeet(feet.value, recording.value ? trial.value ?? undefined : undefined))
const verified = computed(() => feet.value.some((f) => f.check?.verified))
function showBluetooth() {
  transport.value = 'ble'
  current.value = 'devices'
}
function showSerial() {
  transport.value = 'serial'
  current.value = 'devices'
}
watch(() => serial.value?.sample.closeBlocked, (blocked) => { if (blocked) showSerial() })
watch(serial, () => {
  if (serialSampling.value) showSerial()
}, { once: true })
watch(() => ble.value?.closeBlocked, (blocked) => { if (blocked) showBluetooth() })
watch(ble, () => {
  if (!serialSampling.value && (openLinks.value.length || scanning(ble.value))) showBluetooth()
}, { once: true })
const connection = computed(() => {
  if (serialError.value || bleError.value) return '设备状态未知'
  if (serialSampling.value) return serial.value?.sample.saving ? '串口文件处理中' : '串口留样中'
  if (sampling.value) return '蓝牙留样中'
  if (ble.value?.dualReady) return '蓝牙 · 双脚已核验'
  if (serial.value?.phase === 'connected' && serial.value.readings?.dualReady) return '串口 · 双脚已核验'
  if (openLinks.value.length) return '蓝牙诊断 · ' + openLinks.value.length + ' 路'
  if (serial.value?.phase === 'connected') return '串口已打开'
  if (serial.value?.phase === 'closing') return '正在断开串口'
  if (serial.value?.phase === 'opening') return '正在连接串口'
  const sides = snapshot.value?.connectedSides
  if (!sides?.length) return '未连接设备'
  if (sides.length === 2) return '双脚已连接'
  return sides[0] === 'left' ? '左脚已连接' : '右脚已连接'
})

function applyPreferences(settings: Settings) {
  options.value = settings.experiment
  // A scan can be restored by the native feed before the settings arrive.
  if (!diagnosing.value && !scanning(ble.value)) transport.value = options.value.transport
}

async function load() {
  problem.value = ''
  try {
    snapshot.value = await getSnapshot()
    applyPreferences(snapshot.value.settings)
    basicGraphics.value = snapshot.value.basicGraphics || !canRender3D()
  } catch (error) {
    problem.value = errorMessage(error)
  }
}

function canRender3D() {
  try {
    const gl = document.createElement('canvas').getContext('webgl2', { failIfMajorPerformanceCaveat: true })
    if (!gl) return false
    gl.getExtension('WEBGL_lose_context')?.loseContext()
    return true
  } catch {
    return false
  }
}

function saved(settings: Settings) {
  applyPreferences(settings)
  if (snapshot.value) snapshot.value = { ...snapshot.value, settings, settingsUnreadable: false }
}

async function exit() {
  try {
    await closeWindow()
  } catch (error) {
    problem.value = errorMessage(error)
  }
}

// Only the selected receiver may be reopened after an unexpected loss.
// No saved binding, calibration, subscription or recording is resumed here.
watch(() => serial.value?.phase, (phase, previous, cleanup) => {
  const device = serial.value
  const config = options.value
  const port = config.port
  if (previous !== 'connected' || phase !== 'failed' || device?.error?.code !== 'SERIAL_LOST'
    || !config.autoReconnect || !port || port.name !== device.port.name || port.description !== device.port.description) return
  const timer = window.setTimeout(async () => {
    try {
      const found = (await listPorts()).find((p) => p.name === port.name && p.description === port.description)
      if (options.value !== config || serial.value?.epoch !== device.epoch || serial.value.phase !== 'failed') return
      if (found) await serialAction({ type: 'connect', port: found, config: config.serial })
      else problem.value = '未找到原串口，请重新插入接收器并在设备管理中连接。'
    } catch (e) {
      problem.value = errorMessage(e)
    }
  }, 1800)
  cleanup(() => window.clearTimeout(timer))
})

watchEffect(() => {
  document.documentElement.dataset.appearance = snapshot.value?.settings.appearance ?? 'system'
})
onMounted(load)
</script>

<template>
  <div
    v-if="snapshot"
    class="workbench"
    :data-instance="snapshot.instance"
    :data-version="snapshot.version"
    :data-pid="snapshot.pid"
  >
    <aside>
      <div class="brand">
        <img :src="logoLight" class="brand-light" alt="Smartsole" />
        <img :src="logoDark" class="brand-dark" alt="Smartsole" />
      </div>
      <nav aria-label="工作区">
        <button
          v-for="(item, id) in workspaces"
          :key="id"
          :aria-current="id === current ? 'page' : undefined"
          @click="reviewId = undefined; current = id"
        >
          <component :is="item.icon" aria-hidden="true" />{{ item.title }}
        </button>
      </nav>
      <div class="sidebar-footer">
        <p v-if="basicGraphics" class="hint graphics" role="status" aria-label="图形模式">
          基础图形模式 · 三维已停用
        </p>
        <div role="status" aria-label="设备连接状态">
          <span class="dot" :class="{ connected: snapshot.connectedSides.length, diagnosing }"></span>{{ connection }}
        </div>
        <div class="tools">
          <button aria-haspopup="dialog" @click="preferences?.open()">
            <Gear aria-hidden="true" />设置
          </button>
          <button class="icon-button" aria-label="退出 Smartsole" title="退出 Smartsole" @click="exit">
            <Power aria-hidden="true" />
          </button>
        </div>
      </div>
    </aside>
    <main ref="main" :aria-label="page.title">
      <header class="page-heading">
        <div>
          <h1>{{ page.title }}</h1>
          <p role="status" aria-label="采集进度">
            {{ trialError ? '试次状态未知' : trial ? phaseName[trial.phase] : '尚未开始采集' }}
          </p>
        </div>
        <div v-if="current === 'monitor'" class="inline">
          <button class="link" :disabled="recording" @click="layoutDialog?.open()">核对点位</button>
          <button class="secondary" @click="current = 'devices'">
            <SlidersHorizontal aria-hidden="true" />查看设备
          </button>
          <button v-if="!recording" class="primary" :disabled="!!trialError || serialSampling || sampling" @click="newTrial()">
            <Plus aria-hidden="true" />{{ resume ? '继续填写试次' : '新建试次' }}
          </button>
        </div>
        <div v-if="current === 'devices'" role="group" aria-label="连接方式" class="segments">
          <button :aria-pressed="transport === 'serial'" @click="transport = 'serial'">串口</button>
          <button :aria-pressed="transport === 'ble'" @click="transport = 'ble'">蓝牙</button>
        </div>
      </header>
      <p v-if="snapshot.settingsUnreadable" class="warning" role="alert">
        设置无法读取，暂用默认值。请在设置中核对并保存。
      </p>
      <p v-if="problem" class="warning" role="alert">{{ problem }}</p>
      <div v-if="trialError" class="row warning" role="alert">
        {{ trialError }}<button class="link" @click="refreshTrial">重新读取试次状态</button>
      </div>
      <TrialBar v-if="trial && (recording || current !== 'history')" :key="trial.id" :trial="trial" :feet="feet" @devices="current = 'devices'; transport = monitorTransport ?? transport"
        @review="reviewId = trial.id; current = 'history'" @repeat="newTrial(trial.draft, trial.committed ? trial.id : undefined)" />
      <div v-if="serialError" class="row warning" role="alert">
        {{ serialError }}<button class="link" @click="refreshSerial">重新读取串口状态</button>
      </div>
      <div v-if="bleError" class="row warning" role="alert">
        {{ bleError }}<button class="link" @click="refreshBle">重新读取蓝牙状态</button>
      </div>
      <div v-if="ble?.closeBlocked || serial?.sample.closeBlocked" class="warning" role="alert">
        正在留样或校验文件，请先停止并保存，待结果出现后再退出。
      </div>
      <div v-if="serialSampling && (current !== 'devices' || transport !== 'serial')" class="row return-to-sample">
        <span>串口诊断留样中 · 未创建正式试次</span>
        <button class="link" @click="showSerial">返回串口留样</button>
      </div>
      <div v-if="sampling && (current !== 'devices' || transport !== 'ble')" class="row return-to-sample">
        <span>蓝牙诊断留样中 · 未创建正式试次</span>
        <button class="link" @click="showBluetooth">返回留样</button>
      </div>
      <template v-if="current === 'monitor' && monitorTransport && verified">
        <p v-if="monitorTransport === 'serial' && serial?.readings?.lastError" class="warning">最近异常 · {{ serial.readings.lastError }}</p>
        <SignalBoard :feet="signals" />
      </template>
      <FootChecks v-else-if="current === 'monitor' && monitorTransport"
        :serial="serial" :ble="ble" :transport="monitorTransport" readonly />
      <MonitorView v-else-if="current === 'monitor' && !trial" :snapshot="snapshot" :diagnosing="diagnosing" />
      <p v-else-if="current === 'monitor'" class="hint">当前没有实时信号，请在设备管理中核对连接。</p>
      <DevicesView v-else-if="current === 'devices'" :snapshot="snapshot" :serial="serial"
        :transport="transport" :ble="ble" :diagnosing="diagnosing" :recording="recording" />
      <template v-else-if="current === 'history'">
        <p v-if="recording" class="hint">结束并保存后即可复核本次原始记录。</p>
        <TrialReview v-else :focus="reviewId" @repeat="newTrial" @monitor="current = 'monitor'" />
      </template>
      <section v-else class="empty-state">
        <component :is="page.icon" aria-hidden="true" />
        <h2>{{ empty[current][0] }}</h2>
        <p>{{ empty[current][1] }}</p>
        <button class="secondary" @click="current = 'devices'">查看设备</button>
      </section>
    </main>
    <SettingsDialog ref="preferences" :snapshot="snapshot" :serial="serial" :ble="ble" :recording="recording" @saved="saved" />
    <LayoutDialog ref="layoutDialog" :feet="feet"
      :blocked="recording || !!serialError || !!bleError || !!trialError" />
    <TrialDialog ref="trialDialog" :serial="serial" :ble="ble"
      :blocked="!!trialError || !!serialError || !!bleError || serialSampling || sampling || recording"
      @devices="resume = true; current = 'devices'" @started="current = 'monitor'" />
  </div>
  <div v-else class="empty-state startup">
    <h1>Smartsole</h1>
    <p role="status">{{ problem || '正在打开工作台…' }}</p>
    <button v-if="problem" class="primary" @click="load">重试</button>
  </div>
</template>
