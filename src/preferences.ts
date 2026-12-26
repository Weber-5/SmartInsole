import { shallowRef } from 'vue'
import { z } from 'zod'

export const port = z.object({ name: z.string().regex(/^COM[1-9]\d*$/), description: z.string() })
export const config = z.object({
  baudRate: z.int().positive().max(0xffffffff),
  dataBits: z.enum(['Eight', 'Seven', 'Six', 'Five']),
  parity: z.enum(['None', 'Even', 'Odd']),
  stopBits: z.enum(['One', 'Two']),
  flowControl: z.enum(['None', 'Hardware', 'Software']),
})
export const preset: z.infer<typeof config> = {
  baudRate: 512000, dataBits: 'Eight', parity: 'None', stopBits: 'One', flowControl: 'None',
}

export const experiment = z.strictObject({
  transport: z.enum(['serial', 'ble']), port: port.nullable(), serial: config, autoReconnect: z.boolean(),
  format: z.enum(['csv', 'xlsx']), seconds: z.union([z.literal(5), z.literal(10), z.literal(30)]),
  refreshMs: z.union([z.literal(160), z.literal(500)]), millivolts: z.boolean(),
  gait: z.object({
    onMv: z.int().positive().max(19800), offMv: z.int().nonnegative(),
    stanceMs: z.int().positive().max(60000), swingMs: z.int().positive().max(60000),
  }).nullable(),
  division: z.union([z.object({ minutes: z.int().min(1).max(1440) }), z.object({ mib: z.int().min(16).max(16384) })]).nullable(),
})
type Experiment = z.infer<typeof experiment>
export const defaults = (): Experiment => ({
  transport: 'serial', port: null, serial: { ...preset }, autoReconnect: false,
  format: 'csv', seconds: 10, refreshMs: 160, millivolts: false, gait: null, division: null,
})
export const preferences = shallowRef(defaults())

export function settingsProblem(e: Experiment) {
  const c = e.serial
  if (!config.safeParse(c).success) return '波特率须为 1 至 4294967295 的整数。'
  if (c.dataBits === 'Five' && c.stopBits === 'Two') return '5 个数据位不能使用 2 个停止位。'
  if (e.autoReconnect && (!e.port || e.transport !== 'serial')) return '请先选定要尝试重连的串口。'
  if (e.gait && e.gait.offMv >= e.gait.onMv) return '离地阈值应低于触地阈值。'
  if (!experiment.safeParse(e).success) return '请按标注范围填写整数并补全参数。'
  return ''
}
