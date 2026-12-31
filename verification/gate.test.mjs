import test from 'node:test'
import assert from 'node:assert/strict'
import { decide, dependencies, manual, repository, signedOff } from './gate.mjs'

const url = (n) => 'https://github.com/' + repository + '/issues/' + n
const tag = (n) => 'T' + String(n).padStart(2, '0')
const issues = (through = 0) =>
  dependencies.map((ids, k) => ({
    title: '[' + tag(k + 1) + '] 示例',
    number: k + 1,
    url: url(k + 1),
    state: k < through ? 'CLOSED' : 'OPEN',
    stateReason: k < through ? 'COMPLETED' : '',
    labels: [{ name: manual.includes(k + 1) ? 'needs-user-test' : 'ready-for-agent' }],
    blockedBy: { nodes: ids.map((n) => ({ number: n, url: url(n) })), totalCount: ids.length },
  }))
const receipt = (n) => ({
  closedAt: '2026-11-10T11:00:00Z',
  comments: [
    {
      author: { login: 'Weber-5' },
      createdAt: '2026-11-10T10:00:00Z',
      body: tag(n) + ' 实测通过\n证据：脱敏复核编号\n范围：本次确认范围',
    },
  ],
})

test('唯一初始入口为 1，5 不能绕过 4', () => {
  assert.deepEqual(decide(issues()).available, [1])
  assert.equal(decide(issues(), 5).status, 'STOP')
})
test('历史计划的人工节点阻止改领其他任务', () => {
  const result = decide(issues(3), 17)
  assert.equal(result.status, 'STOP')
  assert.equal(result.number, 4)
})
test('只关闭实测票而无用户证据时，禁止压力解析', () => {
  assert.equal(decide(issues(4), 5).status, 'STOP')
  assert.equal(decide(issues(4), 5, receipt).status, 'READY')
})
test('人工票仅关闭且评论明确未通过时仍须停等', () => {
  const review = receipt(4)
  review.comments[0].body = 'T04 实测未通过\n证据：脱敏复核编号\n范围：右脚无通知'
  const result = decide(issues(4), 5, () => review)
  assert.equal(result.status, 'STOP')
  assert.equal(result.number, 4)
  assert.match(result.reason, /用户实测确认/)
})
test('关闭后补写的实测声明不能放行', () => {
  const review = receipt(4)
  review.comments[0].updatedAt = '2026-11-10T11:01:00Z'
  assert.equal(decide(issues(4), undefined, () => review).status, 'STOP')
})
test('非所有者、过期或没有范围的确认不生效', () => {
  const x = receipt(4)
  x.comments[0].author.login = 'someone-else'
  assert(!signedOff(4, x))
  assert(!signedOff(4, { ...receipt(4), since: '2026-11-10T10:30:00Z' }))
  const y = receipt(4)
  y.comments[0].body = 'T04 实测通过\n证据：示例'
  assert(!signedOff(4, y))
})
test('未计划关闭、原生依赖变化和返回不完整时停止', () => {
  const cancelled = issues(4)
  cancelled[3].stateReason = 'NOT_PLANNED'
  assert.equal(decide(cancelled, 5, receipt).status, 'STOP')
  const removed = issues()
  removed[4].blockedBy = { nodes: [], totalCount: 0 }
  assert.throws(() => decide(removed), /依赖已变化/)
  assert.throws(() => decide(issues().slice(1)), /缺少/)
})
test('全部人工节点必须逐一放行，每个关卡都阻止跳票', () => {
  for (const id of manual) {
    const stop = decide(issues(id - 1), undefined, receipt)
    assert.equal(stop.status, 'STOP')
    assert.equal(stop.number, id)
  }
  assert.equal(decide(issues(31), undefined, receipt).status, 'COMPLETE')
})

test('已删除的旧计划不能成为开发授权或实测结论', () => {
  const result = decide([])
  assert.equal(result.status, 'NO_PLAN')
  assert.deepEqual(result.available, [])
  assert.throws(() => decide([], 4), /不能领取/)
  assert.throws(() => decide(issues().slice(0, 30)), /缺少/)
})
