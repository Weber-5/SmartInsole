import { invoke } from '@tauri-apps/api/core'
import { z } from 'zod'
import { diagnostic, fault, useFeed } from './preview'
import { summary, type FootRequest } from './binding'

const port = z.object({ name: z.string().regex(/^COM[1-9]\d*$/), description: z.string() })
const config = z.object({
  baudRate: z.int().positive().max(0xffffffff),
  dataBits: z.enum(['Eight', 'Seven', 'Six', 'Five']),
  parity: z.enum(['None', 'Even', 'Odd']),
  stopBits: z.enum(['One', 'Two']),
  flowControl: z.enum(['None', 'Hardware', 'Software']),
})
export const serialDefaults: z.infer<typeof config> = {
  baudRate: 512000, dataBits: 'Eight', parity: 'None', stopBits: 'One', flowControl: 'None',
}

const rate = z.object({
  state: z.enum(['waiting', 'available', 'querying', 'confirmed', 'setting', 'accepted',
    'rejected', 'conflict', 'timeout', 'mismatch', 'stale', 'wrongConfig']),
  target: z.enum(['L','R']).nullable(),
  confirmedHz: z.int().min(1).max(100).nullable(),
  requestedHz: z.int().min(1).max(100).nullable(),
  ticket: z.uuid().nullable(),
})
export type SerialSummary = z.infer<typeof summary>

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
})

export type Port = z.infer<typeof port>
export type Config = z.infer<typeof config>
export type SerialStatus = z.infer<typeof status>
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
  | { type: 'configure'; epoch: string; request: FootRequest }
  | { type: 'rate'; epoch: string; request: { side: 'L' | 'R'; hz: number; ticket: string } }

export function serialAction(action: SerialAction) {
  return invoke<void>('serial_action', { requestId: crypto.randomUUID(), action })
}
