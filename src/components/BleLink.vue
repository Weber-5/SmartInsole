<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { sides } from '../native'
import { active, deviceLabel, featureLabel, useBleCommand, type Link } from '../ble'
import RawPreview from './RawPreview.vue'

const props = defineProps<{ link: Link }>()
const { send, operate, problem, pending } = useBleCommand()
const feature = ref(props.link.selected ?? '')
const labels = {
  connecting: '正在连接…', discovering: '正在发现服务…', ready: '已连接',
  subscribing: '正在订阅…', subscribed: '已订阅', unsubscribing: '正在取消订阅…',
  closing: '正在断开…', disconnected: '已断开', failed: '连接不可用',
}
const choice = computed(() => props.link.features.find((f) => f.id === feature.value))
const conflict = computed(() => props.link.readings?.conflict)
const observed = computed(() => {
  const data = props.link.readings
  if (!data) return
  const index = data.sides.findIndex((r) => r.count !== '0')
  if (index >= 0) return { ...data.sides[index]!, label: sides[index]!.label }
})
const source = computed(() => {
  if (conflict.value) return '来源冲突'
  return observed.value?.label ?? '蓝牙'
})

watch(() => props.link.selected, (id) => { if (id) feature.value = id })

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
        :disabled="pending || link.phase === 'closing'"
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
        未发现通知或指示特征。请确认硬件支持直连后重试。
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
          :disabled="pending || link.phase !== 'subscribed'"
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
        <p v-else-if="observed" class="hint" role="status">
          {{ observed.label }} · {{ observed.count }} 帧
          <template v-if="observed.interrupted"> · 数据中断</template>
          <template v-else-if="observed.frequencyHz != null"> · {{ observed.frequencyHz.toFixed(1) }} Hz</template>
        </p>
        <p v-else class="hint">等待有效数据</p>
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
.feature { margin: 16px 0 10px; align-items: end; gap: 14px; }
.feature label { display: grid; gap: 6px; flex: 1; color: var(--muted); font-size: .9rem; }
header p, details p { margin-top: 6px; }
.link-panel:last-child { padding-bottom: 12px; }
</style>
