#!/usr/bin/env node
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

export const repository = 'Weber-5/SmartInsole'
export const manual = [4, 19, 22, 31]
// Archived baseline. An empty repository is never a completed or test-approved plan.
export const dependencies = [
  [],
  [1],
  [1],
  [3],
  [4],
  [2, 5],
  [6],
  [6],
  [7, 8],
  [8],
  [9, 10],
  [8],
  [10],
  [13],
  [14],
  [8],
  [1],
  [11, 12, 15, 16, 17],
  [18],
  [15, 16],
  [9],
  [21, 10],
  [22],
  [23],
  [22],
  [7],
  [20, 24, 25, 26],
  [13],
  [28],
  [29, 15, 26],
  [30],
]
const tag = (n) => 'T' + String(n).padStart(2, '0')
const issueLink = (n) => 'https://github.com/' + repository + '/issues/' + n

function readGh(args) {
  const data = execFileSync('gh', args, {
    encoding: 'utf8',
    windowsHide: true,
    timeout: 40000,
    maxBuffer: 4 * 1024 * 1024,
    env: { ...process.env, GH_PROMPT_DISABLED: '1', GH_PAGER: '' },
  })
  return JSON.parse(data)
}

function currentIssues() {
  return readGh([
    'issue',
    'list',
    '--repo',
    repository,
    '--state',
    'all',
    '--limit',
    '100',
    '--json',
    'number,title,state,stateReason,url,labels,blockedBy',
  ])
}

function reviewFor(n) {
  assert(manual.includes(n))
  const query = `query { repository(owner:"Weber-5", name:"SmartInsole") {
    issue(number:${n}) { state stateReason closedAt
      timelineItems(last:1, itemTypes:[REOPENED_EVENT]) {
        nodes { ... on ReopenedEvent { createdAt } }
      }
      comments(last:100) { nodes { author { login } body createdAt updatedAt } }
    }
  }}`
  const item = readGh(['api', 'graphql', '-f', 'query=' + query]).data.repository.issue
  assert(item?.state === 'CLOSED' && item.stateReason === 'COMPLETED', '人工票状态变化，需重新核验')
  return {
    since: item.timelineItems.nodes[0]?.createdAt,
    closedAt: item.closedAt,
    comments: item.comments.nodes,
  }
}

export function signedOff(n, review) {
  if (!manual.includes(n) || !review?.closedAt) return false
  const latestOpen = review.since ? Date.parse(review.since) : 0
  return review.comments.some((comment) => {
    const lines = comment.body
      .trim()
      .split(/\r?\n/)
      .map((s) => s.trim())
    return (
      comment.author?.login === 'Weber-5' &&
      Date.parse(comment.createdAt) > latestOpen &&
      Date.parse(comment.updatedAt ?? comment.createdAt) <= Date.parse(review.closedAt) &&
      lines[0] === tag(n) + ' 实测通过' &&
      lines.some((s) => /^证据[：:]\s*\S/.test(s)) &&
      lines.some((s) => /^范围[：:]\s*\S/.test(s))
    )
  })
}

// Check every reached manual gate, even if another branch could technically start.
export function decide(issues, target, review = () => undefined) {
  if (Array.isArray(issues) && issues.length === 0) {
    assert(target === undefined, '仓库没有活动 Issue，不能领取指定任务')
    return { status: 'NO_PLAN', available: [], reason: '当前没有活动 Issue 计划，不代表旧计划已完成或实测通过。' }
  }
  const indexed = new Map(issues.map((i) => [i.number, i]))
  const graph = dependencies.map((required, index) => {
    const n = index + 1
    const item = indexed.get(n)
    assert(
      item?.url === issueLink(n) && item.title.startsWith('[' + tag(n) + ']'),
      '缺少已审核的 ' + tag(n) + ' 或仓库不匹配',
    )
    const tags = item.labels.map((label) => label.name)
    const human = manual.includes(n)
    assert(tags.includes('needs-user-test') === human, tag(n) + ' 的人工标签不匹配')
    assert(!(human && tags.includes('ready-for-agent')), tag(n) + ' 不能自动领取')
    const edges = item.blockedBy
    assert(edges?.nodes?.length === edges?.totalCount, tag(n) + ' 无法完整读取原生依赖')
    const ids = edges.nodes.map((node) => {
      assert(node.url === issueLink(node.number), '依赖来自未核验的仓库')
      return node.number
    })
    assert(
      ids.length === required.length && required.every((k) => ids.includes(k)),
      tag(n) + ' 依赖已变化，请复核计划',
    )
    assert(item.state === 'OPEN' || item.state === 'CLOSED', '状态未知')
    const done = item.state === 'CLOSED' && item.stateReason === 'COMPLETED'
    return {
      n,
      human,
      done,
      closed: item.state === 'CLOSED',
      ready: tags.includes('ready-for-agent'),
      ids,
    }
  })
  const stop = (item, reason) => ({ status: 'STOP', number: item.n, url: issueLink(item.n), reason })
  for (const item of graph) {
    if (item.closed && !item.done) return stop(item, '未按完成状态关闭，禁止跳过')
    const pending = item.ids.filter((n) => !graph[n - 1].done)
    if (item.done && pending.length) return stop(item, '已关闭任务仍有前置未完成 ' + pending.join(', '))
    if (!item.human) continue
    if (item.done && !signedOff(item.n, review(item.n)))
      return stop(item, '缺少可核验的用户实测确认、证据或范围')
    if (!item.done && pending.length === 0)
      return stop(item, '向用户说明实测步骤并停止本轮，不要跳票或自动关单')
  }
  const open = graph.filter((i) => !i.closed)
  const available = open.filter((i) => !i.human && i.ready && i.ids.every((n) => graph[n - 1].done))
  if (target !== undefined) {
    const item = graph[target - 1]
    assert(item, '指定的 Issue 不在 T01–T31 范围中')
    if (!available.includes(item))
      return stop(
        item,
        item.done ? '此票已经完成' : '人工票、无领取标签或前置未完成。请查看 GitHub 依赖。',
      )
  }
  if (!open.length) return { status: 'COMPLETE' }
  if (!available.length) return stop(open[0], '没有可验证的可开工票')
  const chosen = target ?? available[0].n
  return {
    status: 'READY',
    number: chosen,
    url: issueLink(chosen),
    available: available.map((i) => i.n),
  }
}

if (resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const raw = process.argv[2]
    assert(
      process.argv.length <= 3 && (raw === undefined || /^[1-9]\d*$/.test(raw)),
      '用法 npm.cmd --prefix verification run gate -- 1',
    )
    const result = decide(currentIssues(), raw === undefined ? undefined : Number(raw), reviewFor)
    console.log(JSON.stringify(result, null, 2))
    if (result.status === 'STOP') process.exitCode = 2
  } catch (e) {
    console.error('STOP · 无法验证 GitHub 任务状态。' + e.message)
    process.exitCode = 3
  }
}
