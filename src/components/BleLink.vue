<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { CircleDot, Flag, Square } from '@lucide/vue'
import { sides } from '../native'
import { sourceConflict } from '../binding'
import { active, deviceLabel, featureLabel, receiving, useBleCommand, type Link, type Side } from '../ble'
import RawPreview from './RawPreview.vue'

const props = defineProps<{ link: Link; taken?: Side | null }>()
const { send, operate, problem, pending } = useBleCommand()
const feature = ref(props.link.selected ?? '')
const hardware = ref('')
const firmware = ref('')
const labels = {
  connecting: '正在连接…', discovering: '正在发现服务…', ready: '已连接',
  subscribing: '正在订阅…', subscribed: '已订阅', unsubscribing: '正在取消订阅…',
  closing: '正在断开…', disconnected: '已断开', failed: '连接不可用',
}
const recording = computed(() => props.link.recording)
const sampling = computed(() => !!recording.value || props.link.saving)
const choice = computed(() => props.link.features.find((f) => f.id === feature.value))
const order = computed(() => (recording.value?.step ?? 0) + 1)
const marker = computed(() => (order.value % 2 ? '按下' : '松开') + '第 ' + Math.ceil(order.value / 2) + ' 点')
const canMark = computed(() => !!recording.value?.segmentHasBytes && receiving(props.link))
const hasAll = computed(() => recording.value?.step === 12 && !!recording.value.segmentHasBytes)
const ready = computed(() => receiving(props.link) && !!props.link.side && !sampling.value)
const conflict = computed(() => sourceConflict(props.link))
const observed = computed(() => {
  const data = props.link.readings
  if (!data) return
  const index = data.sides.findIndex((r) => r.count !== '0')
  if (index >= 0) return { ...data.sides[index]!, label: sides[index]!.label }
})
const source = computed(() => {
  if (conflict.value) return '来源冲突'
  const side = sides.find((s) => s.id === props.link.side)
  if (!side) return '足侧未选'
  return side.label + (observed.value?.check.verified ? '（已核验）' : '（待核验）')
})

watch(() => props.link.selected, (id) => { if (id) feature.value = id })

function assign(side: Side) {
  const { subscription, epoch } = props.link
  if (subscription) void operate(epoch, {
    type: 'setSide', subscription, side: props.link.side === side ? null : side,
  })
}

function start() {
  const { subscription, side, epoch } = props.link
  if (ready.value && subscription && side) void operate(epoch, {
    type: 'start', subscription, side, hardware: hardware.value.trim(), firmware: firmware.value.trim(),
  })
}

function togglePreview(visible: boolean) {
  const { subscription, epoch } = props.link
  if (subscription) void operate(epoch, { type: 'preview', subscription, visible })
}
</script>

<template>
  <section class="link-panel" :aria-label="deviceLabel(link.device)">
    <header class="row">
      <div>
        <h3>{{ deviceLabel(link.device) }}</h3>
        <p class="hint" role="status">
          {{ labels[link.phase] }} · 代次 {{ link.epoch.slice(0, 8) }}
          <template v-if="link.services"> · {{ link.services }} 个服务</template>
          <template v-if="link.skipped"> · {{ link.skipped }} 个无法读取</template>
        </p>
      </div>
      <button v-if="active(link)" class="secondary"
        :disabled="pending || sampling || link.phase === 'closing'"
        @click="send({ type: 'disconnect', epoch: link.epoch })">
        {{ link.phase === 'connecting' || link.phase === 'discovering' ? '取消连接' : '断开连接' }}
      </button>
      <button v-else class="secondary" :disabled="pending" @click="send({ type: 'connect', deviceId: link.device.id })">
        重新连接
      </button>
    </header>
    <p v-if="link.problem || problem" class="warning" role="alert">{{ link.problem || problem }}</p>
    <template v-if="link.phase === 'ready' || link.phase === 'subscribing' || link.phase === 'unsubscribing' || link.phase === 'subscribed'">
      <p v-if="!link.features.length" class="warning" role="status">
        未发现可用的通知或指示特征。请核对硬件版本和直连支持情况，再断开重试。
      </p>
      <div v-else class="row feature">
        <label>通知特征
          <select v-model="feature" :disabled="pending || link.phase !== 'ready'" @change="problem = ''">
            <option value="" disabled>请选择服务 / 特征</option>
            <option v-for="item in link.features" :key="item.id" :value="item.id">
              {{ featureLabel(item) }}
            </option>
          </select>
        </label>
        <button v-if="link.subscription" class="secondary"
          :disabled="pending || sampling || link.phase !== 'subscribed'"
          @click="operate(link.epoch, { type: 'unsubscribe', subscription: link.subscription })">
          取消订阅
        </button>
        <button v-else class="primary" :disabled="!choice || pending || link.phase !== 'ready'"
          @click="operate(link.epoch, { type: 'subscribe', featureId: feature })">
          订阅通知
        </button>
      </div>
      <details v-if="choice" class="hint">
        <summary>查看实际 UUID 与句柄</summary>
        <p>服务 <code>{{ choice.service }}</code></p>
        <p>特征 <code>{{ choice.characteristic }}</code> · 句柄 {{ choice.handle }}</p>
      </details>
      <template v-if="link.phase === 'subscribed' && link.subscription">
        <p v-if="conflict" class="warning" role="alert">{{ conflict }}</p>
        <p v-else-if="observed" class="hint">
          {{ observed.wireLabel }} 报文 · 本批对应{{ observed.label }}
          · {{ observed.count }} 帧 · {{ observed.interrupted ? '数据中断' : observed.check.verified ? '已核验' : '请核对实物' }}
        </p>
        <p v-else class="hint">已订阅，等待有效报文。{{ link.readings?.lastError }}</p>
        <div class="row sample-options">
          <div role="group" aria-label="实物足侧">
            <p class="hint">{{ observed?.check.verified ? '已核验足侧' : '待核验足侧' }}</p>
            <div class="inline">
              <button v-for="side in sides" :key="side.id" class="secondary"
                :class="side.id" :aria-pressed="link.side === side.id"
                :disabled="pending || sampling || taken === side.id"
                @click="assign(side.id)">
                {{ side.short }} {{ side.label }}
              </button>
            </div>
          </div>
          <template v-if="!recording">
            <label>硬件版本<input v-model="hardware" :disabled="sampling" maxlength="32" placeholder="未知" /></label>
            <label>固件版本<input v-model="firmware" :disabled="sampling" maxlength="32" placeholder="未知" /></label>
            <button class="primary" :disabled="pending || !ready" @click="start">
              <CircleDot aria-hidden="true" />开始本地留样
            </button>
          </template>
          <p v-else class="progress">
            <strong>留样中 · {{ recording.notifications }} 条通知 · {{ recording.bytes }} 字节</strong>
            <span class="hint">T04-{{ recording.id.slice(0, 8) }} · {{ Math.floor(recording.step / 2) }} / 6 点已松开</span>
          </p>
        </div>
        <div v-if="recording" class="recording">
          <div class="row">
            <div>
              <strong v-if="hasAll">六点操作已标记</strong>
              <strong v-else-if="recording.step === 12">等待最后一次松开后的通知</strong>
              <strong v-else>{{ recording.step === 0 ? '当前空载' : '下一步' }} · {{ marker }}</strong>
              <p class="hint" v-if="!receiving(link)">近期没有通知，请检查鞋垫或停止并保留片段。</p>
              <p class="hint" v-else-if="hasAll">保持空载片刻，然后停止并保存。</p>
              <p class="hint" v-else>保持当前状态数秒，操作实物的同时点击标记。</p>
            </div>
            <div class="inline">
              <button v-if="order <= 12" class="primary" :disabled="pending || !canMark"
                @click="operate(link.epoch, { type: 'mark', sampleId: recording.id, step: order })">
                <Flag aria-hidden="true" />标记{{ marker }}
              </button>
              <button :class="hasAll ? 'primary' : 'secondary'" :disabled="pending"
                @click="operate(link.epoch, { type: 'stop', sampleId: recording.id })">
                <Square aria-hidden="true" />停止并保存
              </button>
            </div>
          </div>
          <p v-if="!hasAll" class="hint">提前停止会保留不完整片段。实物顺序与通道对应关系待核验。</p>
        </div>
        <p v-else-if="link.saving" role="status" class="hint">正在处理本地文件，请等待…</p>
        <p v-else class="hint">
          收到非空通知后按实物选择足侧。仅填版本号，移开双脚后开始，自动标记空载。
        </p>
        <RawPreview v-if="link.preview" :source="source"
          bluetooth :epoch="link.epoch" :data="link.preview" @visibility="togglePreview" />
      </template>
    </template>
  </section>
</template>

<style scoped>
.link-panel { padding-block: 18px 4px; border-top: 1px solid var(--line); }
header > div, label { min-width: 0; }
h3 { overflow-wrap: anywhere; }
.feature, .sample-options { margin: 16px 0 10px; align-items: end; gap: 14px; }
.feature label, .sample-options label { display: grid; gap: 6px; flex: 1; color: var(--muted); font-size: .9rem; }
.sample-options [role=group] p { margin-bottom: 5px; }
button[aria-pressed=true] { background: color-mix(in srgb, currentColor 12%, transparent); border-color: currentColor; }
.progress { display: grid; text-align: right; gap: 4px; }
.recording { padding: 14px 18px; border-radius: 14px; background: var(--soft); margin-block: 14px; }
.recording .row { flex-wrap: wrap; }
.recording p, header p, details p { margin-top: 6px; }
.link-panel:last-child { padding-bottom: 12px; }
@media (max-width: 1100px) {
  .sample-options { flex-wrap: wrap; }
  .sample-options label { min-width: 120px; }
}
</style>
