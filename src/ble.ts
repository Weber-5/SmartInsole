import { invoke } from '@tauri-apps/api/core'
import { ref } from 'vue'
import { z } from 'zod'
import { errorMessage } from './native'
import { summary, type VerifyRequest } from './binding'
import { diagnostic, measurements, useFeed } from './preview'

const side = z.enum(['left', 'right'])
const counter = z.string().regex(/^\d+$/)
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
const recording = z.object({
  id: z.uuid(), step: z.int().min(0).max(12), notifications: counter, bytes: counter,
  segmentHasBytes: z.boolean(),
})
const link = z.object({
  device, epoch: z.uuid(),
  phase: z.enum(['connecting', 'discovering', 'ready', 'subscribing', 'subscribed', 'unsubscribing',
    'closing', 'disconnected', 'failed']),
  features: z.array(feature), services: z.int().nonnegative(), skipped: z.int().nonnegative(),
  selected: z.uuid().nullable(), subscription: z.uuid().nullable(), side: side.nullable(),
  preview: diagnostic.nullable(), readings: summary.nullable(), recording: recording.nullable(),
  saving: z.boolean(), problem: z.string().nullable(),
})
const receipt = z.object({
  id: z.uuid(), side, source: z.uuid(), epoch: z.uuid(), file: z.string(),
  notifications: counter, bytes: counter, marks: z.int().positive().max(13),
  complete: z.boolean(), verified: z.boolean(), detail: z.string(),
})
const overview = z.object({
  scan, links: z.array(link).max(2), recent: z.array(receipt).max(16),
  directory: z.string(), closeBlocked: z.boolean(), dualReady: z.boolean(),
})

export type Overview = z.infer<typeof overview>
export type Link = z.infer<typeof link>
export type Feature = z.infer<typeof feature>
export type Side = z.infer<typeof side>
export type Receipt = z.infer<typeof receipt>
export type Transport = 'serial' | 'ble'

const samples = z.array(z.object({ id: z.uuid(), modifiedMs: z.int().nonnegative() }))
const lineNumber = z.int().positive()
const review = z.object({
  source: z.object({
    sampleId: z.uuid(), sourceId: z.uuid(), hostSession: z.uuid(), connectionEpoch: z.uuid(),
    subscriptionId: z.uuid(), tentativeSide: side, feature,
  }),
  notifications: z.int().positive(), frames: z.int().nonnegative(), invalid: z.int().nonnegative(),
  notices: z.int().nonnegative(), replies: z.int().nonnegative(),
  steps: z.array(lineNumber.nullable()).length(13), start: lineNumber,
  firstError: lineNumber.nullable(), nextError: lineNumber.nullable(),
  rows: z.array(z.object({
    lineNo: lineNumber, firstSeq: counter, seq: counter, recordNo: counter, inBlock: lineNumber,
    rxNs: counter, unixMs: counter, step: z.int().min(0).max(12).nullable(),
    raw: z.string(), truncated: z.boolean(), label: z.enum(['L', 'R']).nullable(),
    values: measurements.nullable(), error: z.string().nullable(),
  })).max(256),
})
export type Review = z.infer<typeof review>

export async function listBleSamples() {
  return samples.parse(await invoke<unknown>('list_ble_samples', { requestId: crypto.randomUUID() }))
}

export async function inspectBleSample(sampleId: string, line: number) {
  return review.parse(await invoke<unknown>('inspect_ble_sample', { requestId: crypto.randomUUID(), sampleId, line }))
}

type Operation =
  | { type: 'subscribe'; featureId: string }
  | { type: 'unsubscribe'; subscription: string }
  | { type: 'preview'; subscription: string; visible: boolean }
  | { type: 'setSide'; subscription: string; side: Side | null }
  | { type: 'verify'; subscription: string; request: VerifyRequest }
  | { type: 'start'; subscription: string; side: Side; hardware: string; firmware: string }
  | { type: 'mark'; sampleId: string; step: number }
  | { type: 'stop'; sampleId: string }

type Command =
  | { type: 'scan' | 'disconnectAll' | 'showDirectory' }
  | { type: 'cancelScan'; scanId: string }
  | { type: 'connect'; deviceId: string }
  | { type: 'disconnect'; epoch: string }
  | { type: 'operate'; epoch: string; operation: Operation }

export const useBle = () => useFeed('ble', overview)
export const active = (link: Link) => !['failed', 'disconnected'].includes(link.phase)
export const receiving = (link: Link) => link.phase === 'subscribed' && link.preview?.signal === 'unverified'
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
