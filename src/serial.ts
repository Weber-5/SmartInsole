import { invoke } from '@tauri-apps/api/core'
import { z } from 'zod'
import { diagnostic, fault, useFeed } from './preview'
import { summary, type VerifyRequest } from './binding'

import { port, config, preset } from './preferences'
export { preset }
const counter = z.string().regex(/^\d+$/)
const rate = z.object({
  state: z.enum(['waiting', 'available', 'querying', 'confirmed', 'setting', 'accepted',
    'rejected', 'conflict', 'timeout', 'mismatch', 'stale', 'wrongConfig']),
  target: z.enum(['L','R']).nullable(),
  confirmedHz: z.int().min(1).max(100).nullable(),
  requestedHz: z.int().min(1).max(100).nullable(),
  ticket: z.uuid().nullable(),
})
const sampleMode = z.enum(['left', 'right', 'both', 'raw'])
export type SampleMode = z.infer<typeof sampleMode>
const totals = {
  id: z.uuid(), mode: sampleMode, blocks: counter, bytes: counter,
  frames: z.tuple([counter, counter]),
}
const sample = z.object({
  ticket: z.uuid(),
  available: z.object({ guided: sampleMode.nullable(), raw: z.boolean() }),
  recording: z.object({
    ...totals, step: z.int().min(0).max(12), totalSteps: z.union([z.literal(0), z.literal(4), z.literal(12)]),
    segmentFrames: z.tuple([counter, counter]), segmentReady: z.boolean(), problem: z.string().nullable(),
  }).nullable(),
  saving: z.boolean(), closeBlocked: z.boolean(),
  recent: z.array(z.object({
    ...totals, epoch: z.uuid(), file: z.string(), marks: z.int().min(1).max(13),
    complete: z.boolean(), verified: z.boolean(), detail: z.string(),
  })).max(16),
})
export type SerialSummary = z.infer<typeof summary>

export async function inspectSerialText(text: string) {
  return summary.parse(await invoke<unknown>('inspect_serial_text', { text, requestId: crypto.randomUUID() }))
}
const status = z.object({
  epoch: z.uuid(),
  port,
  phase: z.enum(['opening', 'connected', 'closing', 'disconnected', 'failed']),
  requested: config,
  actual: config.nullable(),
  error: fault.nullable(),
  preview: diagnostic.nullable(),
  readings: summary.nullable(),
  rate: rate.nullable(),
  sample,
})

export type Port = z.infer<typeof port>
export type Config = z.infer<typeof config>
export type SerialStatus = z.infer<typeof status>
export const isSampling = (s?: SerialStatus | null) => !!(s?.sample.saving || s?.sample.recording)
export const bits = { Eight: 8, Seven: 7, Six: 6, Five: 5 }
export const parity = { None: '无校验', Even: '偶校验', Odd: '奇校验' }
export const stop = { One: 1, Two: 2 }
export const flow = { None: '无流控', Hardware: '硬件流控', Software: '软件流控' }
export const configText = (c: Config) => [
  c.baudRate + ' bit/s', bits[c.dataBits] + ' 数据位', parity[c.parity],
  stop[c.stopBits] + ' 停止位', flow[c.flowControl],
].join(' · ')

export const useSerial = () => useFeed('serial', status.nullable())

export async function listPorts() {
  return z.array(port).parse(await invoke<unknown>('list_serial_ports', { requestId: crypto.randomUUID() }))
}

export type SerialAction =
  | { type: 'connect'; port: Port; config: Config }
  | { type: 'disconnect'; epoch: string }
  | { type: 'preview'; epoch: string; visible: boolean }
  | { type: 'verify'; epoch: string; request: VerifyRequest }
  | { type: 'sample'; epoch: string; request:
      | { type: 'start'; mode: SampleMode; ticket: string; confirmed: boolean; hardware: string; firmware: string }
      | { type: 'mark'; sampleId: string; step: number }
      | { type: 'stop'; sampleId: string }
    }
  | { type: 'rate'; epoch: string; request:
      | { type: 'query'; side: 'L' | 'R'; isolated: boolean }
      | { type: 'set'; side: 'L' | 'R'; isolated: boolean; hz: number; ticket: string }
    }

export function serialAction(action: SerialAction) {
  return invoke<void>('serial_action', { requestId: crypto.randomUUID(), action })
}
