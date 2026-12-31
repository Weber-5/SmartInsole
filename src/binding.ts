import { z } from 'zod'
import { measurements } from './preview'
import { sides } from './native'
import type { Link } from './ble'
import type { SerialStatus } from './serial'

const counter = z.string().regex(/^\d+$/)
export const drawing273 = 'sole273-v1-drawing'
const layout = z.enum(['sole273-v1', drawing273]).nullable()
const vector = z.array(z.number()).length(3)
const channels = z.array(z.number()).length(6)
const calibrationStatus = z.discriminatedUnion('state', [
  z.object({ state: z.literal('idle') }),
  z.object({ state: z.literal('running'), at: counter }),
  z.object({ state: z.literal('saving'), at: counter }),
  z.object({ state: z.literal('failed'), at: counter, message: z.string() }),
  z.object({
    state: z.literal('ready'), at: counter, id: z.uuid(), frames: z.int().positive(), durationMs: z.int().positive(),
    values: z.discriminatedUnion('kind', [
      z.object({ kind: z.literal('pressure'), baselineV: channels, spanV: channels }),
      z.object({ kind: z.literal('imu'), gyroBiasDps: vector, gravityDirection: vector,
        gyroSpanDps: vector, accelerationSpanG: vector }),
    ]),
  }),
])
export const calibration = z.object({ pressure: calibrationStatus, imu: calibrationStatus })
export type CalibrationStatus = z.infer<typeof calibrationStatus>
export function calibrating(value?: z.infer<typeof calibration>) {
  return !!value && [value.pressure, value.imu].some((s) => s.state === 'running' || s.state === 'saving')
}
const foot = z.object({
  wireLabel: z.enum(['L', 'R']),
  count: counter, lastRxMs: counter.nullable(), interrupted: z.boolean(),
  frequencyHz: z.number().nonnegative().nullable(), latest: measurements.nullable(),
  diagnostic: measurements.optional(),
  unchanged: z.array(z.int().min(1).max(6)).max(6),
  check: z.object({
    ticket: z.uuid(), receipt: z.uuid().nullable(), calibration, layout,
  }),
})
export const summary = z.object({
  sides: z.tuple([foot, foot]), invalid: counter, lastError: z.string().nullable(),
  notices: counter, replies: counter, conflict: z.string().nullable(), dualReady: z.boolean(),
})

export type FootAction =
  | { type: 'invalidateCalibration' }
  | { type: 'setLayout'; layout: z.infer<typeof layout> }
  | { type: 'calibrate'; kind: 'pressure' | 'imu' }
export type FootRequest = { side: 'L' | 'R'; ticket: string; action: FootAction }
export type Foot = ReturnType<typeof footStatus>

export function footStatus(side: typeof sides[number], serial?: SerialStatus | null, links?: Link[]) {
  const port = serial?.phase === 'connected' ? serial : undefined
  const index = side.id === 'left' ? 0 : 1
  const subscribed = links?.filter((l) => l.phase === 'subscribed' && l.subscription)
  const link = subscribed?.find((l) => l.readings?.sides[index].check.receipt)
    ?? subscribed?.find((l) => l.readings?.sides[index].lastRxMs)
  const data = port?.readings ?? link?.readings
  const conflict = data?.conflict
  const reading = conflict ? undefined : data?.sides[index]
  const check = reading?.check
  const status = conflict ? '来源冲突'
    : !port && !link ? subscribed?.length ? '等待数据' : '未连接'
    : reading?.interrupted ? '数据中断'
    : check?.receipt && reading?.latest ? '已连接' : '等待有效数据'
  return {
    side, status, conflict, reading, check, link, epoch: port?.epoch ?? link?.epoch,
    source: port?.port.name ?? (link ? '蓝牙 ' + link.device.id.slice(0, 8) : undefined),
  }
}
