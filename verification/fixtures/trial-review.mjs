import { randomUUID } from 'node:crypto'
import { mkdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { DatabaseSync } from 'node:sqlite'

// A documented protocol vector in the disposable offline library only.
// Never connects a device, confirms a binding, or drives the recording path.
export function trialFiles(run) {
  const root = join(run.data, '离线复核')
  const trialId = randomUUID()
  const folder = join(root, trialId)
  mkdirSync(root)
  mkdirSync(folder)
  const catalog = join(run.data, 'catalog.sqlite')
  const part = join(folder, 'part-000001.sqlite')
  const first = readFileSync(new URL('./rf-bm-2642.txt', import.meta.url), 'utf8').split(/\r?\n/)[0]
  const values = first.split(',').slice(1).map(Number)
  const snapshot = {
    schema: 'smartsole.trial.v1', trialId, appVersion: run.stamp.version,
    subject: '0012', activity: '平地步行', number: '03', note: '说明书样例，仅供离线复核',
    side: 'R', wireLabel: 'L', rawOnly: true,
    device: {
      source: { transport: 'serial', connectionEpoch: randomUUID() },
      endpoint: { port: '文档示例', config: { baudRate: 512000 } },
      binding: randomUUID(), frequencyHz: null,
      calibration: { pressure: { state: 'idle' }, imu: { state: 'idle' } },
    },
  }
  const schema = (name) => readFileSync(new URL('../../src-tauri/src/trial/' + name, import.meta.url), 'utf8')
  const db = new DatabaseSync(part)
  try {
    db.exec(readFileSync(new URL('./trial-v1.sql', import.meta.url), 'utf8'))
    db.prepare("INSERT INTO trial (id,snapshot,started_ms,ended_ms,duration_ns,committed,state) VALUES (?,?,1800000000000,1800000000510,510000000,51,'completed')")
      .run(trialId, JSON.stringify(snapshot))
    const row = db.prepare('INSERT INTO observation VALUES (?, ?, ?, ?, ?, ?, NULL, NULL, ?,?,?,?,?,?, ?,?,?,?,?,?, ?,?)')
    db.exec('BEGIN')
    for (let n = 1; n <= 51; n++) {
      const ms = Math.ceil(n / 2) * 18
      row.run(trialId, n, 'R', ms * 1e6, 1800000000000 + ms, n % 2 ? 1 : 2,
        ...values.slice(6, 12), ...values.slice(0, 6), values[12], Buffer.from(first + '\r\n'))
    }
    db.exec('COMMIT')
  } finally {
    db.close()
  }
  const index = new DatabaseSync(catalog)
  try {
    index.exec(schema('catalog.sql'))
    index.prepare('INSERT INTO catalog VALUES (?,?,?,?,?)')
      .run(trialId, snapshot.subject, snapshot.activity, snapshot.number, root)
  } finally {
    index.close()
  }
  return { folder, part, catalog, first, values }
}

// Offline reader fixture only. Both lines are from the manual. The timing,
// reference constants and geometry are test inputs, never hardware evidence.
export function dualFiles(run, timeline = false, gap = false, number, directory = '分脚复核') {
  const root = join(run.data, directory)
  const trialId = randomUUID()
  const folder = join(root, trialId)
  mkdirSync(folder, { recursive: true })
  const catalog = join(run.data, 'catalog.sqlite')
  const part = join(folder, 'part-000001.sqlite')
  const lines = readFileSync(new URL('./rf-bm-2642.txt', import.meta.url), 'utf8').trim().split(/\r?\n/)
  const layout = JSON.parse(readFileSync(new URL('../../src/assets/sole273.json', import.meta.url)))
  const schema = (name) => readFileSync(new URL('../../src-tauri/src/trial/' + name, import.meta.url), 'utf8')
  const source = { transport: 'serial', connectionEpoch: randomUUID() }
  const ready = (values) => ({
    state: 'ready', at: '1800000000000', id: randomUUID(), frames: 200, durationMs: 2000, values,
  })
  const devices = ['L', 'R'].map((side, i) => ({
    side, wireLabel: i ? 'L' : 'R', source, binding: randomUUID(), ticket: randomUUID(),
    // The left uses the drawing. The right retains alpha.15's confirmed layout format.
    ...(i ? { layout } : { layout: null, drawingLayout: layout }),
    endpoint: { port: '说明书样例' }, frequencyHz: i ? 5 : 2.5, confirmedChannels: [6, 5, 4, 3, 2, 1],
    calibration: {
      pressure: ready({ kind: 'pressure', baselineV: Array(6).fill(3.3), spanV: Array(6).fill(0.01) }),
      imu: ready({ kind: 'imu', gyroBiasDps: [0,0,0], gravityDirection: [0,0,1],
        gyroSpanDps: [0,0,0], accelerationSpanG: [0,0,0] }),
    },
  }))
  const snapshot = {
    schema: timeline ? 'smartsole.trial.v4' : 'smartsole.trial.v2', trialId, appVersion: run.stamp.version,
    subject: '文档样例', activity: '双脚离线复核', number: number ?? (gap ? '03' : timeline ? '02' : '01'), note: '测试时间和参考量，仅供核对显示',
    side: 'both', rawOnly: false, devices,
  }
  const db = new DatabaseSync(part)
  try {
    db.exec(timeline ? schema('schema.sql') : readFileSync(new URL('./trial-v2.sql', import.meta.url), 'utf8'))
    db.prepare(`INSERT INTO trial
      (id,snapshot,started_ms,ended_ms,duration_ns,committed,left_count,right_count,state)
      VALUES (?,?,1800000000000,?,?,60,20,40,'completed')`)
      .run(trialId, JSON.stringify(snapshot), timeline ? 1800000010000 : 1800000008000, timeline ? 10e9 : 8e9)
    const events = timeline ? [
      ['start', 0, 0, 1], ['mark', 12, 1600, 1], ['pause', 30, 4000, 1], ['resume', 30, 6000, 2], ['end', 60, 10000, 2],
    ] : []
    if (timeline) {
      if (gap) events.splice(4, 0, ['delay', 31, 6400, 2])
      db.exec('UPDATE trial SET active_ns=8000000000')
      const insert = db.prepare('INSERT INTO trial_event VALUES (?,?,?,?,?,?,?,?,0,0,?)')
      events.forEach(([kind, after, ms, segment], i) =>
        insert.run(randomUUID(), trialId, kind, after + i + 1, after, ms * 1e6, 1800000000000 + ms, segment,
          kind === 'delay' ? JSON.stringify({ side: 'R', cause: 'delayed', fromNs: 4e9, untilNs: 6.4e9, device: null }) : null))
    }
    const row = db.prepare('INSERT INTO observation VALUES (?, ?, ' + (timeline ? '?, ?, ' : '') +
      '?, ?, ?, ?, ?, NULL, NULL, ?,?,?,?,?,?, ?,?,?,?,?,?, ?,?)')
    const counts = [0, 0]
    db.exec('BEGIN')
    for (let n = 0; n < 60; n++) {
      const i = n % 3 === 0 ? 0 : 1
      const ms = 400 * (1 + Math.floor(n / 3)) + (timeline && n >= 30 ? 2000 : 0)
      const order = timeline ? [n + 1 + events.filter(([, after]) => after <= n).length, n < 30 ? 1 : 2] : []
      const raw = lines[1 - i]
      const v = raw.split(',').slice(1).map(Number)
      row.run(trialId, n + 1, ...order, devices[i].side, ++counts[i], ms * 1e6, 1800000000000 + ms, n % 3 + 1,
        ...v.slice(6, 12), ...v.slice(0, 6), v[12], Buffer.from(raw + '\r\n'))
    }
    db.exec('COMMIT')
  } finally {
    db.close()
  }
  const index = new DatabaseSync(catalog)
  try {
    index.exec(schema('catalog.sql'))
    index.prepare('INSERT INTO catalog VALUES (?,?,?,?,?)')
      .run(trialId, snapshot.subject, snapshot.activity, snapshot.number, root)
  } finally {
    index.close()
  }
  return { part, catalog, lines }
}
