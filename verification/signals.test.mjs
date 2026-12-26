import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { bucket, response, weights, series } from '../src/signals.ts'

const sole = JSON.parse(readFileSync(new URL('../src/assets/sole273.json', import.meta.url)))
const values = { fsrV: [3.1, 3.3, 3, 2, 1, 0], accelerationG: [0, 0.2, -1], gyroDps: [25, -1, 2] }
const baseline = [3, 3, 3, 3, 3, 3]

test('原始读数、压降、六点合计和 IMU 各轴使用独立单位，缺基线不补值', () => {
  const before = structuredClone(values)
  assert.deepEqual(response(values.fsrV, baseline), [0, 0, 0, 1, 2, 3])
  assert.equal(response(values.fsrV, undefined), undefined)
  assert.equal(response(values.fsrV, [3]), undefined)
  const rows = [{ ms: 0, values }]
  const value = (kind, channel, base) => series(rows, kind, channel, base, 0, 1)[0]?.v
  assert.equal(value('relative', 0), undefined)
  assert.equal(value('relative', 0, baseline), 6)
  assert.equal(value('voltage', 0), 12.4)
  assert.equal(value('voltage', 6), 0)
  assert.equal(value('relative', 6, baseline), 3)
  assert.equal(value('acceleration', 3), -1)
  assert.equal(value('gyro', 1), 25)
  assert.deepEqual(values, before)
})

test('273 mm 参考图每只脚 P6 在上、P1 在下，左右仅镜像一次，插值过测点', () => {
  const { L, R } = sole.pointsMm
  assert.equal(sole.lengthMm, 273)
  assert.equal(sole.widthMm, 95.5)
  assert.equal(L.length, 6)
  assert.equal(R.length, 6)
  for (let i = 0; i < 6; i++) {
    assert(Math.abs(L[i][0] + R[i][0] - sole.widthMm) < 1e-10)
    assert.equal(L[i][1], R[i][1])
    if (i) assert(L[i][1] < L[i - 1][1])
    for (const points of [L, R]) {
      const w = weights(points, ...points[i])
      assert.deepEqual(w, points.map((_, j) => Number(i === j)))
    }
  }
  assert(L[5][0] > sole.widthMm / 2 && R[5][0] < sole.widthMm / 2)
  const w = weights(L, 43, 70)
  assert(w.every((n) => n > 0 && n < 1))
  assert(Math.abs(w.reduce((sum, n) => sum + n, 0) - 1) < 1e-10)
})

test('同一像素内按原顺序保留首尾和极值，同一时刻多行不覆盖，断流处分段', () => {
  const points = [3, 5, 9, 4, 1, 7].map((v) => ({ ms: 0, v }))
  points.push({ ms: 1000, v: 4 })
  const expected = [points[0], points[2], points[4], points[5]]
  assert.deepEqual(bucket(points, 0, 1500, 1), [expected, [points[6]]])
  assert.deepEqual(bucket([], 0, 1000, 400), [])
})

test('暂停后即使同一毫秒也不跨段连线', () => {
  const rows = [1, 2].map((segment) => ({ ms: 40, values, segment }))
  const samples = series(rows, 'voltage', 1, undefined, 0, 100)
  assert.deepEqual(bucket(samples, 0, 100, 1), [[samples[0]], [samples[1]]])
})

test('反复切换窗口及通道不修改两脚原始帧，也不按对侧频率插值', () => {
  const left = Array.from({ length: 101 }, (_, i) => ({ ms: i * 100, values }))
  const right = Array.from({ length: 301 }, (_, i) => ({ ms: Math.floor(i / 3) * 100, values }))
  const before = structuredClone([left, right])
  for (const channel of [1, 4, 0, 6]) {
    for (const start of [0, 5000, 0]) {
      const a = series(left, 'voltage', channel, undefined, start, 10000)
      const b = series(right, 'relative', channel, baseline, start, 10000)
      assert.equal(a.length, 101 - start / 100)
      assert.equal(b.length, 301 - 3 * start / 100)
      for (const n of [1, 10, 1000]) bucket(b, start, 10000, n)
    }
  }
  assert.deepEqual([left, right], before)
})
