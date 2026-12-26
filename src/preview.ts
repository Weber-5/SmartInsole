import { Channel, invoke } from '@tauri-apps/api/core'
import { nextTick, onMounted, onUnmounted, ref, shallowRef } from 'vue'
import { z } from 'zod'
import { errorMessage } from './native'

const counter = z.string().regex(/^\d+$/)
const axis = z.tuple([z.number(), z.number(), z.number()])
export const measurements = z.object({
  accelerationG: axis, gyroDps: axis, fsrV: z.array(z.number()).length(6), batteryV: z.number(),
})

export function formatReading(value: number | undefined, digits = 6) {
  if (value === undefined) return '—'
  if (Math.abs(value) >= 10000 || (value !== 0 && Math.abs(value) < 10 ** -digits)) {
    return value.toExponential(3)
  }
  return value.toFixed(digits)
}

export const diagnostic = z.object({
  visible: z.boolean(),
  signal: z.enum(['waiting', 'noPayload', 'unverified', 'interrupted']),
  totalBlocks: counter,
  totalBytes: counter,
  notices: counter,
  lastRxMs: counter.nullable(),
  blocks: z.array(z.object({
    number: counter,
    rxNs: counter,
    unixMs: counter,
    length: z.int().positive(),
    kind: z.enum(['notice', 'mixed', 'fragment', 'unverified']),
    bytes: z.array(z.int().min(0).max(255)).max(256),
  })).max(24),
})
export type Diagnostic = z.infer<typeof diagnostic>

export const fault = z.object({
  requestId: z.uuid(), scope: z.string(), code: z.string(), message: z.string(), retryable: z.boolean(),
})

// Owned by the workbench, not by the page that happens to be visible.
export function useFeed<T>(source: string, schema: z.ZodType<T>) {
  const state = shallowRef<T>()
  const problem = ref('')
  let current = ''
  async function subscribe() {
    const subscriptionId = crypto.randomUUID()
    current = subscriptionId
    problem.value = ''
    const channel = new Channel<unknown>()
    channel.onmessage = async (message) => {
      if (current !== subscriptionId) return
      const result = schema.safeParse(message)
      if (!result.success) {
        problem.value = '设备状态格式无法识别，请刷新工作台。'
        return
      }
      state.value = result.data
      await nextTick()
      try {
        await invoke('ack_' + source, { subscriptionId })
      } catch (error) {
        if (current === subscriptionId) problem.value = errorMessage(error)
      }
    }
    try {
      await invoke('subscribe_' + source, { subscriptionId, channel })
    } catch (error) {
      if (current === subscriptionId) problem.value = errorMessage(error)
    }
  }
  onMounted(subscribe)
  onUnmounted(() => { current = '' })
  return { state, problem, subscribe }
}

export function localTime(ms: string) {
  const date = new Date(Number(ms))
  return date.toLocaleTimeString('zh-CN', { hour12: false, fractionalSecondDigits: 3,
    hour: '2-digit', minute: '2-digit', second: '2-digit' })
}
