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
    ticket: z.uuid(), order: z.array(z.int().min(1).max(6)).max(6),
    dropV: z.array(z.number().nonnegative()).length(6).nullable(),
    verified: z.boolean(), receipt: z.uuid().nullable(), calibration, layout,
  }),
})
export const summary = z.object({
  sides: z.tuple([foot, foot]), invalid: counter, lastError: z.string().nullable(),
  notices: counter, replies: counter, conflict: z.string().nullable(), dualReady: z.boolean(),
})

export type VerifyAction =
  | { type: 'begin' | 'confirm' | 'reset' | 'invalidateCalibration' }
  | { type: 'point'; channel: number }
  | { type: 'setLayout'; layout: z.infer<typeof layout> }
  | { type: 'calibrate'; kind: 'pressure' | 'imu' }
export type VerifyRequest = { side: 'L' | 'R'; ticket: string; action: VerifyAction }
export type Foot = ReturnType<typeof footStatus>

export function sourceConflict(link: Link) {
  if (link.readings?.conflict) return link.readings.conflict
  if (link.side && link.readings) {
    const opposite = link.readings.sides[link.side === 'left' ? 1 : 0]
    if (opposite.count !== '0') return '报文 ' + opposite.wireLabel + ' 与所选足侧不符，请按实物重新选择。'
  }
}

export function footStatus(side: typeof sides[number], serial?: SerialStatus | null, links?: Link[]) {
  const port = serial?.phase === 'connected' ? serial : undefined
  const link = links?.find((l) => l.phase === 'subscribed' && l.subscription && l.side === side.id)
  const data = port?.readings ?? link?.readings
  const conflict = link ? sourceConflict(link) : port?.readings?.conflict
  const reading = conflict ? undefined : data?.sides[side.id === 'left' ? 0 : 1]
  const check = reading?.check
  const status = conflict ? '来源冲突'
    : !port && !link ? links?.some((l) => l.phase === 'subscribed') ? '未选来源' : '未连接'
    : reading?.interrupted ? '数据中断'
    : !reading?.latest ? '已连接，等待数据'
    : check?.verified ? '已核验' : check?.dropV ? '核验中' : '待核验'
  return {
    side, status, conflict, reading, check, link, epoch: port?.epoch ?? link?.epoch,
    source: port?.port.name ?? (link ? '蓝牙 ' + link.device.id.slice(0, 8) : undefined),
    sampling: !!(port?.sample.recording || port?.sample.saving || link?.recording || link?.saving),
  }
}
