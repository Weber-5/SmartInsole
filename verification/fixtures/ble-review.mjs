import { randomUUID } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

// Exercise the offline reader in the disposable profile. The protocol vector
// is public documentation, never a substitute for hardware evidence.
export function reviewFiles(run) {
  const folder = join(run.data, 'diagnostics')
  mkdirSync(folder)
  const id = randomUUID()
  const bad = randomUUID()
  const first = readFileSync(new URL('./rf-bm-2642.txt', import.meta.url), 'utf8').split(/\r?\n/)[0]
  const frame = first + '\r\n'
  const rows = [{
    type: 'header', sampleId: id, schema: 'smartsole.ble.diagnostic.v1', transport: 'BLE',
    hostSession: randomUUID(), sourceId: randomUUID(), subscriptionId: randomUUID(), connectionEpoch: randomUUID(),
    feature: { id: randomUUID(), service: randomUUID(), characteristic: randomUUID(), handle: 27, mode: 'notify' },
    tentativeSide: 'right', sideVerified: false,
  }]
  let bytes = 0
  for (let step = 0; step <= 12; step++) {
    rows.push({
      type: 'marker', step, action: step === 0 ? 'unloaded' : step % 2 ? 'press' : 'release',
      ...(step ? { physicalPoint: Math.ceil(step / 2) } : {}),
    })
    let data = frame.repeat(25)
    if (step === 0) data = Array(6).fill('00').join(':') + ' CONNECTED 0\r\n' + frame.slice(0, -1)
    if (step === 1) data = '\n' + frame + 'L,0\r\n' + frame
    if (step === 12) data = frame.repeat(5) + 'unknown\r\n' + frame
    const payload = Buffer.from(data, 'ascii')
    rows.push({
      type: 'notification', step, subscriptionSeq: String(9007199254740993n + BigInt(step)),
      length: payload.length, hex: payload.toString('hex').toUpperCase(),
    })
    bytes += payload.length
  }
  rows.push({
    type: 'end', notifications: '13', bytes: String(bytes), marks: 13,
    complete: true, allStepsRecorded: true, segmentsWithBytes: Array(13).fill(true),
    silentIntervals: '0', outOfOrder: false,
  })
  const text = rows.map((r, i) => JSON.stringify({
    ...r, recordNo: String(i + 1), unixMs: String(1800000000000 + i), rxNs: String(i * 1000000),
  }) + '\n').join('')
  const path = join(folder, 'T04-' + id + '.jsonl')
  writeFileSync(path, text)
  writeFileSync(join(folder, 'T04-' + bad + '.jsonl'), text)
  writeFileSync(join(folder, 'T04-' + id + '.incomplete.jsonl'), '')
  writeFileSync(join(folder, 'T04-S-' + id + '.jsonl'), '')
  return { id, bad, first, path, text }
}
