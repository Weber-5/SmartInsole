import { invoke } from '@tauri-apps/api/core'
import { z } from 'zod'
import { experiment } from './preferences'
import { calibration } from './binding'
import { measurements, useFeed } from './preview'

const side = z.enum(['L', 'R'])
const scope = z.enum(['L', 'R', 'both'])
const count = z.int().nonnegative()
const counts = z.tuple([count, count])
const stamp = z.string().regex(/^\d+$/)
const directory = z.object({ token: z.uuid(), path: z.string() })
const identity = z.object({
  subject: z.string(), activity: z.string(), number: z.string(), side: scope, note: z.string(), rawOnly: z.boolean(),
})
const pin = z.object({ receipt: z.uuid(), ticket: z.uuid() })
const cause = z.enum(['silent', 'disconnected', 'invalidated', 'delayed', 'verified'])
const gap = z.object({
  id: z.uuid(), side, cause, fromNs: stamp, detectedNs: stamp, untilNs: stamp.nullable(), estimated: z.boolean(), missing: count.nullable(),
})
const source = z.discriminatedUnion('transport', [
  z.object({ transport: z.literal('serial'), connectionEpoch: z.uuid() }),
  z.object({ transport: z.literal('BLE'), connectionEpoch: z.uuid(), subscriptionId: z.uuid(), sourceId: z.uuid() }),
])
const points = z.array(z.tuple([z.number(), z.number()])).length(6)
const layout = z.object({
  id: z.literal('sole273-v1'), lengthMm: z.literal(273), widthMm: z.literal(95.5), diameterMm: z.literal(20),
  pointsMm: z.object({ L: points, R: points }),
})
const device = z.object({
  side, wireLabel: side, source, binding: z.uuid(), calibration, frequencyHz: z.number().nullable(),
  endpoint: z.object({ port: z.string().optional(), config: z.object({ baudRate: count }).optional() }),
  layout: layout.nullable(), drawingLayout: layout.optional(),
}).refine((d) => !(d.layout && d.drawingLayout)).nullable()
const event = z.object({
  id: z.uuid(), kind: z.enum(['start', 'mark', 'pause', 'resume', 'lost', 'restored', 'delay', 'end']),
  side: side.nullable(), cause: cause.nullable(), device,
  atNs: stamp, unixMs: stamp, acceptNo: z.int().positive(), afterRecord: count,
  segment: z.int().positive(), boundaryDrops: counts, note: z.string(),
})
const draft = identity.extend({ directory: z.uuid(), inputs: z.tuple([pin.nullable(), pin.nullable()]) })
const progress = z.object({
  id: z.uuid(), requestId: z.uuid(), phase: z.enum(['starting', 'recording', 'pausing', 'paused', 'resuming', 'interrupted', 'finalizing', 'completed', 'incomplete', 'failed']),
  received: counts, lastRx: z.tuple([stamp.nullable(), stamp.nullable()]), causes: z.tuple([cause.nullable(), cause.nullable()]),
  footMs: counts, pendingMs: count,
  activeMs: count, segment: z.int().positive(), markCount: count, lastMarkMs: count.nullable(), boundaryDrops: counts,
  draft, path: z.string().nullable(), accepted: count, committed: count, elapsedMs: count,
  sideCounts: counts, writtenCounts: counts, lost: z.tuple([z.boolean(), z.boolean()]),
  message: z.string().nullable(), closeBlocked: z.boolean(),
})
const check = z.discriminatedUnion('ok', [
  z.object({ ok: z.literal(true), spaceMiB: count }),
  z.object({ ok: z.literal(false), message: z.string(), suggestion: z.string() }),
])
const info = z.object({ directory, recent: z.uuid().nullable(), suggestion: z.string().nullable() })
const observation = measurements.extend({
    recordNo: z.int().positive(), sideNo: z.int().positive(), side, rxNs: stamp, unixMs: stamp, frameInChunk: z.int().positive(),
    acceptNo: z.int().positive(), segment: z.int().positive(),
    deviceTick: z.int().nullable(), deviceSeq: z.int().nullable(), raw: z.string(),
  })
const item = z.object({
  active: z.boolean().default(false), id: z.uuid(), subject: z.string(), activity: z.string(), number: z.string(), path: z.string(),
  info: z.object({
    side: scope, startedMs: z.int(), durationMs: count.nullable(), rawOnly: z.boolean(), counts,
    state: z.enum(['completed', 'incomplete']), gaps: count, reason: z.string().nullable(),
  }).nullable(),
})
const cursor = z.object({
  atNs: stamp, recordNo: count.nullable(), lost: z.tuple([z.boolean(), z.boolean()]), paused: z.boolean(),
  marker: z.uuid().nullable(), rows: observation.array().max(200),
})
const interval = z.object({
  fromNs: stamp, untilNs: stamp, counts, activeNs: stamp, footNs: z.tuple([stamp, stamp]), marks: count,
  gaps: gap.extend({ clipFromNs: stamp, clipUntilNs: stamp }).array(),
})
const removal = z.object({
  token: z.uuid(),
  details: item.omit({ info: true }).extend({ count, parts: count, startedMs: stamp }),
})
export type TrialItem = z.infer<typeof item>
export type TrialCursor = z.infer<typeof cursor>
export type Interval = z.infer<typeof interval>
export type Selection = { fromNs: string; untilNs: string }
export type Filter = { subject: string; activity: string; number: string; dayStartMs: number | null; dayEndMs: number | null }
const review = z.object({
  snapshot: identity.extend({
    trialId: z.uuid(), schema: z.enum(['smartsole.trial.v1', 'smartsole.trial.v2', 'smartsole.trial.v3', 'smartsole.trial.v4']), appVersion: z.string(),
    devices: z.tuple([device, device]), partNo: z.int().positive().optional(),
    preferences: experiment.omit({ port: true }).optional(),
  }),
  path: z.string(), count, counts, state: z.enum(['completed', 'incomplete']),
  startedMs: stamp, endedMs: stamp.nullable(), reason: z.string().nullable(), durationMs: count.nullable(),
  activeMs: count.nullable(), footMs: counts.nullable(), gaps: gap.array(), events: z.array(event),
  durationNs: stamp.nullable(), untilNs: stamp,
  rows: z.array(observation).min(1).max(50),
})

const tracePoint = z.object({ ms: z.number().nonnegative(), values: measurements, segment: count.optional() })
const trace = z.object({ pin, rows: z.array(tracePoint) }).nullable()
const traces = z.object({ cursor: count, nowMs: z.number().nonnegative(), feet: z.tuple([trace, trace]) })
export type TracePoint = z.infer<typeof tracePoint>

export type TrialDraft = z.infer<typeof draft>
export type TrialGap = z.infer<typeof gap>
export type TrialProgress = z.infer<typeof progress>
export type TrialEvent = z.infer<typeof event>
export type TrialDirectory = z.infer<typeof directory>
export type TrialReview = z.infer<typeof review>
export type TrialIdentity = z.infer<typeof identity>
export const useTrial = () => useFeed('trial', progress.nullable())
export const footName = (s: TrialIdentity['side']) => s === 'both' ? '双脚' : s === 'L' ? '左脚' : '右脚'
export const scopeName = (s: TrialIdentity['side']) => s === 'both' ? '双脚 · 分别记录' : footName(s) + ' · ' + (s === 'L' ? '右脚' : '左脚') + '未采集'
export const isActive = (s?: TrialProgress | null) => !!s && ['starting', 'recording', 'pausing', 'paused', 'resuming', 'interrupted', 'finalizing'].includes(s.phase)
export const phaseName = {
  starting: '启动中', recording: '采集中', finalizing: '保存中',
  interrupted: '全部中断', pausing: '正在暂停', paused: '已暂停', resuming: '正在继续',
  completed: '已保存', incomplete: '未完成', failed: '未保存',
}

export const causeName = {
  silent: '停报', disconnected: '连接已断开', invalidated: '核验失效', delayed: '接收间隔过长', verified: '核验后恢复',
}

type Action =
  | { type: 'info'; repeat: string | null }
  | { type: 'choose' | 'chooseDefault' }
  | { type: 'suggest'; subject: string; activity: string }
  | { type: 'restore'; id: string; side: 'L' | 'R'; pin: z.infer<typeof pin> }
  | { type: 'traces'; after: number }
  | { type: 'start' | 'preflight'; draft: TrialDraft }
  | { type: Control | 'show' | 'events'; id: string }
  | { type: 'annotate'; id: string; marker: string; note: string }
  | { type: 'review'; id: string; from: number }
  | { type: 'list'; filter: Filter }
  | { type: 'select'; id: string; selection: Selection }
  | { type: 'seek'; id: string; stamp: string; record: number; step: number }
  | { type: 'scanRecovery'; custom: boolean }
  | { type: 'repair'; token: string }
  | { type: 'copyTrial'; id: string }
  | { type: 'chooseExport' }
  | { type: 'export'; id: string; folder: string | null; selection: Selection | null; format: 'csv' | 'xlsx' }
  | { type: 'exportStatus'; token: string; cancel: boolean }
  | { type: 'showExport'; token: string }
  | { type: 'previewRemoval'; id: string }
  | { type: 'remove'; id: string; token: string }

function request(action: Action, requestId: string = crypto.randomUUID()) {
  return invoke<unknown>('trial_action', { requestId, action })
}

export async function trialInfo(repeat: string | null = null) { return info.parse(await request({ type: 'info', repeat })) }
export async function chooseDirectory() { return directory.nullable().parse(await request({ type: 'choose' })) }
export async function chooseDefault() { return directory.extend({ spaceMiB: count }).nullable().parse(await request({ type: 'chooseDefault' })) }
export async function suggestNumber(subject: string, activity: string) { return z.string().parse(await request({ type: 'suggest', subject, activity })) }
export async function readTraces(after: number) { return traces.parse(await request({ type: 'traces', after })) }
export async function preflight(value: TrialDraft) { return check.parse(await request({ type: 'preflight', draft: value })) }
export async function startTrial(value: TrialDraft, requestId: string) {
  return z.uuid().parse(await request({ type: 'start', draft: value }, requestId))
}
export async function reviewTrial(id: string, from: number) {
  return review.parse(await request({ type: 'review', id, from }))
}
export type Control = 'mark' | 'pause' | 'resume' | 'stop' | 'keepOpen' | 'finishForClose'
export function trialControl(id: string, type: Control) { return request({ type, id }) }
export async function trialEvents(id: string) { return event.array().parse(await request({ type: 'events', id })) }
export function annotate(id: string, marker: string, note: string) { return request({ type: 'annotate', id, marker, note }) }
export function showTrial(id: string) { return request({ type: 'show', id }) }

export function restoreFoot(id: string, side: 'L' | 'R', receipt: string, ticket: string) {
  return request({ type: 'restore', id, side, pin: { receipt, ticket } })
}

export async function listTrials(filter: Filter) { return item.array().parse(await request({ type: 'list', filter })) }
export async function selectRange(id: string, selection: Selection) { return interval.parse(await request({ type: 'select', id, selection })) }
export async function seek(id: string, at: string, record = 0, step = 0) {
  return cursor.parse(await request({ type: 'seek', id, stamp: at, record, step }))
}
export async function previewRemoval(id: string) { return removal.parse(await request({ type: 'previewRemoval', id })) }
export async function removeTrial(id: string, token: string) {
  return z.object({ path: z.string() }).parse(await request({ type: 'remove', id, token }))
}

const exported = z.object({
  path: z.string(), count, counts, firstRecord: count.nullable(), lastRecord: count.nullable(), gaps: count,
  committed: count, fromNs: stamp, untilNs: stamp, state: z.enum(['completed', 'incomplete']),
})
export async function chooseExport() { return directory.nullable().parse(await request({ type: 'chooseExport' })) }
export async function exportTrial(token: string, id: string, folder: string | null, selection: Selection | null, format: 'csv' | 'xlsx') {
  const result = await request({ type: 'export', id, folder, selection, format }, token)
  return { token, ...exported.parse(result) }
}
export async function exportStatus(token: string, cancel: boolean) {
  const result = await request({ type: 'exportStatus', token, cancel })
  return z.object({ done: count, total: count, checking: z.boolean() }).nullable().parse(result)
}
export function showExport(token: string) { return request({ type: 'showExport', token }) }

const recovery = z.object({
  token: z.uuid(),
  summary: z.object({
    path: z.string(), status: z.enum(['ready', 'missing', 'damaged']), known: count,
    pending: count, skipped: count, incomplete: count,
    items: z.array(z.object({ subject: z.string(), activity: z.string(), number: z.string(), count, incomplete: z.boolean() })),
  }),
})
export async function scanRecovery(custom: boolean) {
  return recovery.nullable().parse(await request({ type: 'scanRecovery', custom }))
}
export async function repairIndex(token: string) {
  return z.object({ repaired: count, backup: z.string().nullable(), recent: z.uuid() }).parse(await request({ type: 'repair', token }))
}
export async function copyTrial(id: string) {
  return z.object({ path: z.string(), count, counts, state: z.enum(['completed', 'incomplete']) })
    .nullable().parse(await request({ type: 'copyTrial', id }))
}
