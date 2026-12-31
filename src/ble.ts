import { invoke } from '@tauri-apps/api/core'
import { ref } from 'vue'
import { z } from 'zod'
import { errorMessage } from './native'
import { summary, type FootRequest } from './binding'
import { diagnostic, useFeed } from './preview'

const device = z.object({
  id: z.uuid(), name: z.string(), suffix: z.string().regex(/^[A-F0-9]{4}$/),
  rssi: z.int(), hint: z.boolean(),
})
const feature = z.object({
  // Vendor GATT identifiers are arbitrary 128-bit GUIDs. Only our own
  // subscription and row identifiers have the RFC UUID variant and version.
  id: z.uuid(), service: z.guid(), characteristic: z.guid(), handle: z.int().nonnegative(),
  mode: z.enum(['notify', 'indicate']),
})
const scan = z.object({
  id: z.uuid().nullable(),
  phase: z.enum(['idle', 'starting', 'scanning', 'cancelling', 'cancelled', 'complete', 'failed']),
  devices: z.array(device).max(128),
  problem: z.string().nullable(),
  limited: z.boolean(),
})
const link = z.object({
  device, epoch: z.uuid(),
  phase: z.enum(['connecting', 'discovering', 'ready', 'subscribing', 'subscribed', 'unsubscribing',
    'closing', 'disconnected', 'failed']),
  features: z.array(feature), services: z.int().nonnegative(), skipped: z.int().nonnegative(),
  selected: z.uuid().nullable(), subscription: z.uuid().nullable(),
  preview: diagnostic.nullable(), readings: summary.nullable(), problem: z.string().nullable(),
})
const overview = z.object({ scan, links: z.array(link).max(2), dualReady: z.boolean() })

export type Overview = z.infer<typeof overview>
export type Link = z.infer<typeof link>
export type Feature = z.infer<typeof feature>
export type Transport = 'serial' | 'ble'

type Operation =
  | { type: 'subscribe'; featureId: string }
  | { type: 'unsubscribe'; subscription: string }
  | { type: 'preview'; subscription: string; visible: boolean }
  | { type: 'configure'; subscription: string; request: FootRequest }

type Command =
  | { type: 'scan' | 'disconnectAll' | 'showDirectory' }
  | { type: 'cancelScan'; scanId: string }
  | { type: 'connect'; deviceId: string }
  | { type: 'disconnect'; epoch: string }
  | { type: 'operate'; epoch: string; operation: Operation }

export const useBle = () => useFeed('ble', overview)
export const active = (link: Link) => !['failed', 'disconnected'].includes(link.phase)
export const scanning = (status?: Overview) =>
  !!status && ['starting', 'scanning', 'cancelling'].includes(status.scan.phase)
export const deviceLabel = (item: z.infer<typeof device>) =>
  (item.name || '未命名设备') + ' · …' + item.suffix + ' · ' + item.id.slice(0, 8)

export function shortUuid(id: string) {
  const match = /^0000([0-9a-f]{4})-0000-1000-8000-00805f9b34fb$/i.exec(id)
  return (match?.[1] ?? id).toUpperCase()
}

export function featureLabel(f: Feature) {
  const service = shortUuid(f.service)
  const id = shortUuid(f.characteristic)
  const hint = service === 'FFE0' && id === 'FFE1' ? ' · 旧版候选' : ''
  const mode = f.mode === 'notify' ? '通知' : '指示'
  return service + ' / ' + id + ' · ' + mode + ' · 句柄 ' + f.handle + hint
}

export function useBleCommand() {
  const pending = ref(false)
  const problem = ref('')
  async function send(command: Command) {
    if (pending.value) return
    pending.value = true
    problem.value = ''
    try {
      await invoke<void>('ble_action', { requestId: crypto.randomUUID(), command })
    } catch (e) {
      problem.value = errorMessage(e)
    } finally {
      pending.value = false
    }
  }
  const operate = (epoch: string, operation: Operation) => send({ type: 'operate', epoch, operation })
  return { send, operate, pending, problem }
}
