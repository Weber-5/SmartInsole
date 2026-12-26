import test from 'node:test'
import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { journeys } from './journeys.mjs'
import { cleanRun, doctor } from './desktop.mjs'
import { repo, checkedBuild, tools } from './target.mjs'
import { inspectSample } from './sample-evidence.mjs'
import { spawnSync } from 'node:child_process'

test('Windows 发布配置仅允许本地主窗口及明确列出的命令', () => {
  const config = (path) => JSON.parse(readFileSync(join(repo, 'src-tauri', path), 'utf8'))
  const { security } = config('tauri.conf.json').app
  const permission = config('capabilities/workbench.json')
  assert.deepEqual(security.capabilities, ['workbench'])
  assert.equal(permission.local, true)
  assert.equal(permission.remote, undefined)
  assert.deepEqual(permission.windows, ['main'])
  assert.deepEqual(permission.platforms, ['windows'])
  assert.deepEqual([...permission.permissions].sort(), [
    'allow-get-snapshot', 'allow-save-settings', 'core:window:allow-close',
    'allow-list-serial-ports', 'allow-inspect-serial-text', 'allow-serial-action',
    'allow-subscribe-serial', 'allow-ack-serial', 'allow-ble-action', 'allow-subscribe-ble', 'allow-ack-ble',
    'allow-list-ble-samples', 'allow-inspect-ble-sample',
    'allow-trial-action', 'allow-subscribe-trial', 'allow-ack-trial',
  ].sort())
  assert.match(security.csp, /script-src 'self';/)
  assert.match(security.csp, /connect-src ipc: http:\/\/ipc\.localhost;/)
  assert.match(security.csp, /object-src 'none'; frame-src 'none';/)
  assert.doesNotMatch(security.csp, /unsafe-|https:|\*/)
  assert.deepEqual(readdirSync(join(repo,'src-tauri','capabilities')), ['workbench.json'])
  const bundle = config('tauri.windows.conf.json').bundle
  assert.equal(bundle.active, true)
  assert.deepEqual(bundle.targets, ['nsis'])
  assert.equal(bundle.windows.webviewInstallMode.type, 'offlineInstaller')
  assert.equal(bundle.windows.nsis.installMode, 'currentUser')
  assert.equal(bundle.windows.allowDowngrades, false)
})

test('验收技能的功能地图与真实命令一一对应', () => {
  const root = join(repo, '.cursor/skills/verify-smartsole')
  const text = (file) => readFileSync(join(root, file), 'utf8').replaceAll('\r', '')
  const instructions = text('SKILL.md')
  assert.match(instructions, /^---\nname: verify-smartsole\ndescription: .+\n---/)
  for (const key of ['Launch', 'Doctor', 'Drive', 'Evidence', 'Cleanup', 'Helpers']) {
    assert(instructions.includes('## ' + key + '\n'))
  }
  const index = text('features/README.md')
  const entries = readdirSync(join(root, 'features')).filter(
    (k) => k.endsWith('.md') && k !== 'README.md',
  )
  assert.deepEqual(
    entries.sort(),
    Object.keys(journeys)
      .map((n) => n + '.md')
      .sort(),
  )
  for (const file of entries) {
    const name = file.slice(0, -3)
    const content = text('features/' + file)
    assert(index.includes('](' + file + ')'))
    assert.deepEqual(content.match(/^## .+$/gm), [
      '## Sub-features',
      '## How to get to it (user POV)',
      '## Driving it with Smartsole Desktop',
      '## Gotchas',
    ])
    assert(content.includes('Preconditions:'))
    assert(content.includes('npm.cmd --prefix verification run desktop -- run ' + name))
    assert.equal(typeof journeys[name], 'function')
  }
})

test('诊断和清理拒绝任意路径或非本次工作区', async () => {
  await assert.rejects(doctor('../unknown'), /Invalid verification id/)
  await assert.rejects(cleanRun({ id: '../unknown', data: repo }), /Invalid verification id/)
  await assert.rejects(cleanRun({ id: '1234567890123-abcdef123456', data: repo }), {
    code: 'ERR_ASSERTION',
  })
})

test('没有实际应用时桌面验收必须以 WAITING_FOR_APP 退出，不能虚报成功', () => {
  assert.throws(() => checkedBuild({}), { code: 'WAITING_FOR_APP' })
  const result = spawnSync(process.execPath, ['verify.mjs', 'run', 'startup'], {
    cwd: tools, env: { ...process.env, SMARTSOLE_VERIFY_EXE: '' }, encoding: 'utf8',
    windowsHide: true, timeout: 15000,
  })
  assert.equal(result.status, 2)
  assert.match(result.stderr, /WAITING_FOR_APP/)
  assert.doesNotMatch(result.stdout, /Doctor OK|passed/)
})

test('桌面验收不能以外部程序冒充项目目标', () => {
  assert.throws(() => checkedBuild({
    SMARTSOLE_VERIFY_EXE: process.execPath, SMARTSOLE_VERIFY_ISOLATED: '1',
    SMARTSOLE_VERIFY_VERSION: process.version,
  }), /当前仓库|Windows/)
})

test('只读留样复核拒绝目录遍历、未完成文件和多文件输入，不回显路径', async () => {
  const name = 'T04-S-00000000-0000-4000-8000-000000000000.jsonl'
  for (const invalid of ['../' + name, name + '.partial', join(repo, name), name.replace('.jsonl', '.partial')]) {
    await assert.rejects(inspectSample(invalid, repo), { message: 'Invalid diagnostic record' })
  }
  for (const args of [[], ['../' + name], [name + '.partial'], [name, name], [name]]) {
    const result = spawnSync(process.execPath, ['sample-evidence.mjs', ...args], {
      cwd: tools, env: { ...process.env, SMARTSOLE_DATA_DIR: 'relative-private-path' },
      encoding: 'utf8', windowsHide: true, timeout: 10000,
    })
    assert.equal(result.status, 1)
    assert.equal(result.stdout, '')
    assert.match(result.stderr, /未能核实留样/)
    assert.doesNotMatch(result.stderr, /relative-private-path|T04-S-|00000000/)
  }
})

test('相同的原始 L 报文在串口 v1 按标签计数，在 v2 按实物右脚计数', async (t) => {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'smartsole-serial-')))
  t.after(() => rmSync(root, { recursive: true }))
  mkdirSync(join(root, 'diagnostics'))
  const sampleId = '00000000-0000-4000-8000-000000000000'
  const name = 'T04-S-' + sampleId + '.incomplete.jsonl'
  const line = readFileSync(join(tools, 'fixtures/rf-bm-2642.txt'), 'utf8').split(/\r?\n/)[0]
  const data = Buffer.from(line + '\r\n')
  const header = {
    type: 'header', schema: 'smartsole.serial.diagnostic.v1', transport: 'serial', mode: 'raw',
    sampleId, hostSession: sampleId, connectionEpoch: sampleId, sideVerified: false,
    precedingBlock: '0', startsMidLine: false,
  }
  const block = {
    type: 'block', step: 0, streamBlock: '1', length: data.length, hex: data.toString('hex').toUpperCase(),
    rowEnds: [[data.length, 'L']], firstRowAcrossMarker: false,
  }
  const end = { type: 'end', complete: false, marks: 1, blocks: '1', bytes: String(data.length), framesLR: ['1', '0'] }
  const read = () => {
    const rows = [header, { type: 'marker', step: 0, action: 'rawStart' }, block, end]
    writeFileSync(join(root, 'diagnostics', name), rows.map((row, i) =>
      JSON.stringify({ ...row, recordNo: String(i + 1), rxNs: String(i), unixMs: String(i) }) + '\n').join(''))
    return inspectSample(name, root)
  }
  const old = await read()
  assert.equal(old.schema, header.schema)
  assert.deepEqual(old.framesLR, [1, 0])
  header.schema = 'smartsole.serial.diagnostic.v2'
  await assert.rejects(read(), /Invalid diagnostic record/)
  header.wireToFoot = { L: 'R', R: 'L' }
  await assert.rejects(read(), /Invalid diagnostic record/)
  end.framesLR = ['0', '1']
  const current = await read()
  assert.equal(current.schema, header.schema)
  assert.deepEqual(current.framesLR, [0, 1])
  block.rowEnds[0][1] = 'R'
  await assert.rejects(read(), /Invalid diagnostic record/)
})
