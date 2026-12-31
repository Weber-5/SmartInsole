import { shallowRef } from 'vue'
import { z } from 'zod'

export const experiment = z.strictObject({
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
  format: 'csv', seconds: 10, refreshMs: 160, millivolts: false, gait: null, division: null,
})
export const preferences = shallowRef(defaults())

export function settingsProblem(e: Experiment) {
  if (e.gait && e.gait.offMv >= e.gait.onMv) return '离地阈值应低于触地阈值。'
  if (!experiment.safeParse(e).success) return '请按标注范围填写整数并补全参数。'
  return ''
}
