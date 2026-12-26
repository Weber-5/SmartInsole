import type { TracePoint } from './trial'
import type { CalibrationStatus } from './binding'

export type Kind = 'relative' | 'voltage' | 'acceleration' | 'gyro'
export type Datum = { ms: number; v: number; segment?: number }

export function reference(status: CalibrationStatus | undefined) {
  if (status?.state === 'ready' && status.values.kind === 'pressure') return status.values.baselineV
}

export function response(volts: number[], baseline: number[] | undefined) {
  if (volts.length !== 6 || baseline?.length !== 6) return
  const delta = volts.map((v, i) => Math.max(0, baseline[i]! - v))
  if (delta.every(Number.isFinite)) return delta
}

// Inverse squared distance in drawing coordinates. Exact sensor hits use the reading itself.
export function weights(points: number[][], x: number, y: number) {
  const d2 = points.map((p) => (p[0]! - x) ** 2 + (p[1]! - y) ** 2)
  const hit = d2.indexOf(0)
  if (hit >= 0) return d2.map((_, i) => Number(i === hit))
  const sum = d2.reduce((s, d) => s + 1 / d, 0)
  return d2.map((d) => 1 / d / sum)
}

export function series(rows: TracePoint[], kind: Kind, channel: number, baseline: number[] | undefined, start: number, end: number) {
  const out: Datum[] = []
  for (const { ms, values, segment } of rows) {
    if (ms < start || ms > end) continue
    const data = kind === 'acceleration' ? values.accelerationG : kind === 'gyro' ? values.gyroDps
      : kind === 'voltage' ? values.fsrV : response(values.fsrV, baseline)
    if (!data) continue
    const v = channel ? data[channel - 1] : data.reduce((sum, n) => sum + n, 0)
    if (v !== undefined && Number.isFinite(v)) out.push(segment === undefined ? { ms, v } : { ms, v, segment })
  }
  return out
}

// Keep first, min, max and last in source order. Never key by timestamp.
export function bucket(points: Datum[], start: number, end: number, width: number) {
  const paths: Datum[][] = []
  const pixel = (p: Datum) => Math.floor((p.ms - start) * width / (end - start))
  let path: Datum[] = []
  for (let i = 0; i < points.length;) {
    if (!i || points[i]!.segment !== points[i - 1]!.segment || points[i]!.ms - points[i - 1]!.ms > 500) {
      path = []
      paths.push(path)
    }
    const x = pixel(points[i]!)
    let lo = i
    let hi = i
    let j = i + 1
    while (j < points.length && points[j]!.segment === points[i]!.segment && points[j]!.ms - points[j - 1]!.ms <= 500 && pixel(points[j]!) === x) {
      if (points[j]!.v < points[lo]!.v) lo = j
      if (points[j]!.v > points[hi]!.v) hi = j
      j++
    }
    for (const n of new Set([i, Math.min(lo, hi), Math.max(lo, hi), j - 1])) path.push(points[n]!)
    i = j
  }
  return paths
}
