import { ref, shallowRef, watch, type Ref } from 'vue'
import sole from './assets/sole273.json'
import { drawing273, type Foot } from './binding'
import { sides } from './native'
import { reference } from './signals'
import { readTraces, type TracePoint, type TrialProgress, type TrialReview } from './trial'

export type SignalFoot = {
  side: typeof sides[number]
  status: string
  source: string | undefined
  lastRxMs: string | null | undefined
  frequencyHz: number | null | undefined
  count: string | undefined
  values: TracePoint['values'] | null | undefined
  baseline: number[] | undefined
  points: number[][] | undefined
  provisional: boolean
  ticket?: string | undefined
  warning?: string | undefined
  rows?: TracePoint[]
}

export function liveFeet(feet: Foot[], trial: TrialProgress | undefined): SignalFoot[] {
  return feet.map(({ side, check, reading, source, status, conflict, link }, i) => {
    const input = trial?.draft.inputs[i]
    const lost = trial && input && (trial.lost[i] || input.receipt !== check?.receipt)
    const valid = !lost && check?.verified && !reading?.interrupted
    const footStatus = valid ? (trial?.phase === 'paused' ? '暂停中 · 仅预览' : '足侧已核验') : status
    return {
      side, source, status: lost ? '录制中断' : trial && !input ? '仅预览 · ' + footStatus : footStatus,
      lastRxMs: reading?.lastRxMs, frequencyHz: reading?.frequencyHz, count: reading?.count,
      values: !lost && !reading?.interrupted ? reading?.latest : null,
      baseline: valid && !(input && trial?.draft.rawOnly) ? reference(check.calibration.pressure) : undefined,
      points: valid && check.layout ? sole.pointsMm[side.short] : undefined,
      provisional: check?.layout === drawing273,
      ticket: valid ? check.ticket : undefined,
      warning: conflict || link?.readings?.lastError || (reading?.unchanged.length
        ? 'P' + reading.unchanged.join('、P') + ' 已有 5 秒读数未变，请按压核对。' : undefined),
    }
  })
}

export function pageFeet(page: TrialReview): SignalFoot[] {
  return sides.map((side, i) => {
    const rows = page.rows.filter((r) => r.side === side.short)
    const last = rows.at(-1)
    const restored = last && page.events.slice().reverse().find((e) => e.kind === 'restored' && e.side === side.short && e.acceptNo < last.acceptNo)
    const device = restored?.device ?? page.snapshot.devices[i]
    return {
      side, status: !device ? '未采集' : last ? '本页末帧' : '本页无观测',
      source: device?.endpoint.port ?? device?.source.transport,
      lastRxMs: last?.unixMs, frequencyHz: device?.frequencyHz, count: device ? String(page.counts[i]) : undefined,
      values: last, points: (device?.layout ?? device?.drawingLayout)?.pointsMm[side.short],
      provisional: !!device?.drawingLayout,
      baseline: page.snapshot.rawOnly ? undefined : reference(device?.calibration.pressure),
      rows: rows.filter((r) => !restored || restored.acceptNo < r.acceptNo)
        .map((r) => ({ ms: Number(r.rxNs) / 1e6, values: r, segment: r.segment })),
    }
  })
}

// Display polling runs only in the visible live chart. The native receiver and
// trial writer never wait for the renderer. Restart from its ring after hiding.
export function useTraces(enabled: Ref<boolean>, refreshMs: Ref<number>) {
  const data = shallowRef<Awaited<ReturnType<typeof readTraces>>>()
  const error = ref('')
  watch(enabled, (visible, _, cleanup) => {
    data.value = undefined
    if (!visible) return
    let active = true
    let timer: number
    async function refresh() {
      try {
        const update = await readTraces(data.value?.cursor ?? 0)
        if (!active) return
        for (const [i, foot] of update.feet.entries()) {
          const old = data.value?.feet[i]
          if (foot && old?.pin.receipt === foot.pin.receipt && old.pin.ticket === foot.pin.ticket) {
            foot.rows = old.rows.filter((p) => p.ms >= update.nowMs - 30000).concat(foot.rows).slice(-6400)
          }
        }
        data.value = update
        error.value = ''
      } catch {
        if (active) {
          data.value = undefined
          error.value = '曲线读取失败，正在重试。请在试次状态查看保存进度。'
        }
      }
      if (active) timer = window.setTimeout(refresh, refreshMs.value)
    }
    cleanup(() => {
      active = false
      window.clearTimeout(timer)
    })
    void refresh()
  }, { immediate: true })
  return { data, error }
}
