import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { join } from 'node:path'
import { readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { get, put, launch, shutdown } from './desktop.mjs'
import { reviewFiles } from './fixtures/ble-review.mjs'

const control = (page, name) => page.getByRole('button', { name, exact: true })
const dialog = (page) => page.getByRole('dialog', { name: '设置' })
const appearance = (page) => page.locator('html').getAttribute('data-appearance')
const files = (run) =>
  readdirSync(run.data)
    .filter((name) => !['webview', 'webview-basic', '.owner'].includes(name))
    .sort()

async function capture(run, page, name) {
  const path = join(run.dir, name)
  await page.screenshot({ path: path + '.png', scale: 'css', animations: 'disabled' })
  let tree = await page.locator('body').ariaSnapshot()
  // Discovery never selects a target. Keep neighbouring broadcast names out
  // of accessibility evidence, including failure captures.
  if (tree.includes('选择蓝牙设备')) {
    tree = tree.replace(/^(\s*- option ).*dBm.*$/gm, '$1"已隐藏附近设备标识"')
  }
  writeFileSync(path + '.aria.yml', tree + '\n')
  run.log('observed', { evidence: name, appearance: await appearance(page), dataFiles: files(run) })
}

async function click(run, page, name) {
  run.log('click', { name })
  await control(page, name).click()
}

async function atWorkspace(session, label) {
  const page = session.page
  await page
    .getByRole('main', { name: label, exact: true })
    .getByRole('heading', { name: label, level: 1, exact: true })
    .waitFor()
  assert.equal(await control(page, label).getAttribute('aria-current'), 'page')
  assert.equal(await page.locator('[aria-current="page"]').count(), 1)
  assert.equal(
    await page.locator('[data-instance]').getAttribute('data-instance'),
    session.meta.instance,
  )
  assert.equal(await page.getByRole('status', { name: '设备连接状态' }).innerText(), '未连接设备')
  await page.getByText('尚未开始采集', { exact: true }).waitFor()
  assert.equal(Number(await page.locator('[data-instance]').getAttribute('data-pid')), session.meta.pid)
  assert.equal(await page.locator('[data-instance]').getAttribute('data-version'), session.meta.version)
}

async function layout(run, page, name) {
  const geometry = await page.evaluate(() =>
    [...document.querySelectorAll('aside, main, .monitor, .insoles, .signals')].map((el) => ({
      name: el.className || el.tagName,
      width: el.clientWidth, height: el.clientHeight,
      overflowX: el.scrollWidth - el.clientWidth, overflowY: el.scrollHeight - el.clientHeight,
    })),
  )
  run.log('layout', { name, geometry })
  assert(geometry.every((g) => !g.overflowX && !g.overflowY), JSON.stringify(geometry))
}

async function checkBrand(page) {
  const brand = page.getByRole('img', { name: 'Smartsole', exact: true })
  await brand.waitFor()
  const src = await brand.evaluate(async (img) => {
    await img.decode()
    return img.currentSrc
  })
  const scheme = await page.locator('html').evaluate((el) => getComputedStyle(el).colorScheme)
  assert(['light', 'dark'].includes(scheme))
  assert(new URL(src).pathname.startsWith('/assets/Smartsole-' + scheme + '-'))
  if ((await appearance(page)) !== 'system') assert.equal(scheme, await appearance(page))
}

async function checkIdle(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  assert.equal(await page.getByRole('navigation').getByRole('button').count(), 5)
  const panel = page.getByRole('region', { name: '采集状态' })
  assert.equal(await panel.getByText('未连接', { exact: true }).count(), 2)
  await panel.getByText('暂无信号', { exact: true }).waitFor()
  assert.equal(await page.getByRole('status', { name: '保存状态' }).innerText(), '无待保存数据')
  assert.doesNotMatch(await page.getByRole('main').innerText(), /\d+(?:\.\d+)?\s*(?:Hz|%|N|kPa|V)|采集中|已保存/)
  await checkBrand(page)
  await page.getByText('等待连接鞋垫', { exact: true }).waitFor()
  assert.equal(await appearance(page), 'system')
  assert.deepEqual(files(run), [], 'Opening a clean profile must not create a trial')
  await capture(run, page, '01-start')
}

export async function startup(run, session) {
  await checkIdle(run, session)
  const { page } = session
  assert.match(session.meta.instance, /^[0-9a-f-]{36}$/)
  // Only the isolated WebView goes offline. Leave the host and other apps alone.
  await page.context().setOffline(true)
  try {
    run.log('reload', { entry: '实时监测', offline: true })
    await page.reload({ waitUntil: 'domcontentloaded' })
    await atWorkspace(session, '实时监测')
    await checkBrand(page)
    const resources = await page.evaluate(() => ({
      online: navigator.onLine,
      origins: [...new Set(performance.getEntriesByType('resource').map((r) => new URL(r.name).origin))],
    }))
    run.log('resources', resources)
    assert.equal(resources.online, false)
    assert(resources.origins.every((origin) => ['http://tauri.localhost', 'http://ipc.localhost'].includes(origin)))
    assert.deepEqual(files(run), [])
    await capture(run, page, '02-reload')
  } finally {
    await page.context().setOffline(false)
  }
  const original = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  for (const [width, height] of [[900, 560], [1440, 600], [1586, 992], [original.width, original.height]]) {
    await page.setViewportSize({ width, height })
    const name = '03-layout-' + width + 'x' + height
    await capture(run, page, name)
    await layout(run, page, name)
  }
}

export async function navigation(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  const routes = [
    ['查看设备', '设备管理', '鞋垫设备'],
    ['步态分析', '步态分析', '暂无步态数据'],
    ['IMU 姿态', 'IMU 姿态', '等待惯性数据'],
    ['历史记录', '历史记录', '暂无实验记录'],
    ['设备管理', '设备管理', '鞋垫设备'],
    ['实时监测', '实时监测', '等待连接鞋垫'],
  ]
  for (const [n, [entry, tab, content]] of routes.entries()) {
    await click(run, page, entry)
    await atWorkspace(session, tab)
    await page.getByText(content, { exact: true }).first().waitFor()
    if (tab === '设备管理') {
      assert.equal(
        await page
          .getByRole('region', { name: '鞋垫设备' })
          .getByText('未连接', { exact: true })
          .count(),
        2,
      )
    }
    await capture(run, page, '1' + n + '-navigation')
  }
  run.log('keyboard', { entry: '步态分析', key: 'Enter' })
  await control(page, '步态分析').focus()
  await page.keyboard.press('Enter')
  await atWorkspace(session, '步态分析')
  await capture(run, page, '16-keyboard')
  await click(run, page, '实时监测')
  await atWorkspace(session, '实时监测')
  // A reload requests another snapshot of the same native instance.
  await page.reload({ waitUntil: 'domcontentloaded' })
  await atWorkspace(session, '实时监测')
  assert.deepEqual(files(run), [], 'Browsing the workspaces must not produce a trial')
}

async function openAndSelect(run, page, label) {
  await click(run, page, '设置')
  await dialog(page).waitFor()
  run.log('select-radio', { name: label })
  await dialog(page).getByRole('radio', { name: label, exact: true }).check()
}

export async function settings(run, session) {
  const { page } = session
  const preferences = join(run.data, 'preferences.json')
  for (const [index, close] of ['取消', '关闭设置', 'Escape'].entries()) {
    await openAndSelect(run, page, '浅色')
    if (index === 0) await capture(run, page, '20-draft')
    if (close === 'Escape') {
      run.log('keyboard', { key: 'Escape' })
      await page.keyboard.press('Escape')
    } else await click(run, page, close)
    await dialog(page).waitFor({ state: 'hidden' })
    assert.equal(await appearance(page), 'system')
    assert(await control(page, '设置').evaluate((el) => document.activeElement === el))
    assert.deepEqual(files(run), [])
    await capture(run, page, '2' + (index + 1) + '-cancel')
  }

  for (const [label, value] of [
    ['浅色', 'light'],
    ['跟随系统', 'system'],
    ['深色', 'dark'],
  ]) {
    await openAndSelect(run, page, label)
    await click(run, page, '保存')
    await dialog(page).waitFor({ state: 'hidden' })
    assert.equal(await appearance(page), value)
    await checkBrand(page)
    assert.deepEqual(get(preferences), { appearance: value })
    assert.deepEqual(files(run), ['preferences.json'])
    put(join(run.dir, 'saved-' + value + '.json'), get(preferences))
    await capture(run, page, '24-saved-' + value)
  }
  await shutdown(run, session, { viaUI: true })
  const restart = await launch(run)
  assert.notEqual(restart.meta.instance, session.meta.instance)
  await atWorkspace(restart, '实时监测')
  assert.equal(await appearance(restart.page), 'dark')
  await click(run, restart.page, '设置')
  assert(await dialog(restart.page).getByRole('radio', { name: '深色' }).isChecked())
  assert.deepEqual(get(preferences), { appearance: 'dark' })
  await capture(run, restart.page, '25-restart')
  await click(run, restart.page, '取消')
  assert.deepEqual(files(run), ['preferences.json'])
  return restart
}

export async function serial(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '查看设备')
  await atWorkspace(session, '设备管理')
  const panel = page.getByRole('region', { name: '串口接收器' })
  const pick = (name) => panel.getByRole('combobox', { name, exact: true })
  const baud = panel.getByRole('spinbutton', { name: '波特率 (bit/s)' })
  const connect = control(page, '连接串口')
  const listStatus = panel.getByRole('status', { name: '串口列表状态' })
  const windowsPorts = () => execFileSync(
    'powershell.exe',
    ['-NoProfile', '-NonInteractive', '-Command', '[System.IO.Ports.SerialPort]::GetPortNames()'],
    { encoding: 'utf8', windowsHide: true, timeout: 15000 },
  ).trim().split(/\r?\n/).filter((s) => /^COM[1-9]\d*$/.test(s)).sort()
  const checkList = async () => {
    await listStatus.filter({ hasText: /已发现|未发现/ }).waitFor()
    const names = await pick('串口').locator('option:not([disabled])').evaluateAll(
      (options) => options.map((o) => o.value).sort(),
    )
    assert.deepEqual(names, windowsPorts(), 'Displayed ports must match independent Windows enumeration')
    run.log('serial-enumeration', { portCount: names.length, opened: false })
    return names
  }
  const checkPreset = async () => {
    assert.equal(await baud.inputValue(), '512000')
    for (const [label, value] of [['数据位', 'Eight'], ['校验', 'None'], ['停止位', 'One'], ['流控', 'None']])
      assert.equal(await pick(label).inputValue(), value)
  }
  const initial = await checkList()
  await checkPreset()
  assert(await connect.isDisabled())
  assert.equal(await pick('串口').inputValue(), '')
  await capture(run, page, '30-serial')
  await click(run, page, '刷新端口')
  assert.deepEqual(await checkList(), initial)
  if (initial.length) {
    run.log('select-port', { selected: true, openRequested: false })
    await pick('串口').selectOption(initial[0])
    assert(await connect.isEnabled())
    await click(run, page, '刷新端口')
    await checkList()
    assert.equal(await pick('串口').inputValue(), initial[0])
    if (initial.length > 1) {
      await pick('串口').selectOption(initial[1])
      assert.equal(await pick('串口').inputValue(), initial[1])
      run.log('switch-port', { openRequested: false })
    }
  } else {
    assert(await pick('串口').isDisabled())
    assert.match(await listStatus.innerText(), /检查驱动/)
  }
  run.log('edit-port', { baud: 0, expect: 'rejected' })
  await baud.fill('0')
  await panel.getByRole('alert').filter({ hasText: '波特率' }).waitFor()
  assert(await connect.isDisabled())
  await capture(run, page, '31-serial-invalid')
  await baud.fill('115200')
  await pick('校验').selectOption('Even')
  await pick('流控').selectOption('Hardware')
  await pick('停止位').selectOption('Two')
  await pick('数据位').selectOption('Five')
  await panel.getByRole('alert').filter({ hasText: '停止位' }).waitFor()
  assert(await connect.isDisabled())
  await pick('数据位').selectOption('Seven')
  assert.equal(await connect.isEnabled(), initial.length > 0)
  await capture(run, page, '32-serial-edited')
  await click(run, page, '恢复 4.0 预设')
  await checkPreset()
  assert.equal(await page.getByRole('alert').count(), 0)
  await page.getByText('原始字节预览', { exact: true }).waitFor()
  await capture(run, page, '33-serial-restored')
  const original = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  await page.setViewportSize({ width: 900, height: 560 })
  await capture(run, page, '34-serial-compact')
  assert(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth))
  await page.setViewportSize(original)
  await click(run, page, '实时监测')
  await atWorkspace(session, '实时监测')
  assert.deepEqual(files(run), [], 'Configuring serial diagnostics cannot create a trial')
}

export async function bluetooth(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '设备管理')
  await click(run, page, '蓝牙')
  await atWorkspace(session, '设备管理')
  const status = page.getByRole('status', { name: '扫描状态' })
  const selection = page.getByRole('combobox', { name: '选择蓝牙设备' })
  await status.filter({ hasText: '等待扫描' }).waitFor()
  assert.equal(await control(page, '蓝牙').getAttribute('aria-pressed'), 'true')
  assert(await control(page, '连接设备').isDisabled())
  assert(await selection.isDisabled())
  await page.getByText(join(run.data, 'diagnostics'), { exact: true }).waitFor()
  await capture(run, page, '40-ble-ready')
  const help = page.getByText('如何核对原始通知与六点留样', { exact: true })
  await help.click()
  await page.getByText(/通知或指示特征/).waitFor()
  await capture(run, page, '41-ble-guide')
  await help.click()
  const scan = async () => {
    await click(run, page, '扫描设备')
    await status.filter({ hasText: /正在扫描|扫描失败/ }).waitFor({ timeout: 10000 })
    if ((await status.innerText()).includes('扫描失败'))
      throw Error('Cannot verify scanning on this adapter: ' + (await page.getByRole('alert').first().innerText()))
  }
  await scan()
  await capture(run, page, '42-ble-scanning')
  await click(run, page, '取消扫描')
  await status.filter({ hasText: '已取消扫描' }).waitFor()
  await capture(run, page, '43-ble-cancelled')
  await scan()
  run.log('reload', { entry: '蓝牙扫描' })
  await page.reload({ waitUntil: 'domcontentloaded' })
  await status.filter({ hasText: '正在扫描' }).waitFor()
  await atWorkspace(session, '设备管理')
  assert.equal(await control(page, '蓝牙').getAttribute('aria-pressed'), 'true', 'Reload keeps the active scan over the serial preference')
  await status.filter({ hasText: '扫描完成' }).waitFor({ timeout: 18000 })
  const count = await selection.locator('option:not([disabled])').count()
  assert((await status.innerText()).includes('发现 ' + count + ' 个设备'))
  assert.equal(await selection.inputValue(), '')
  assert.equal(await selection.isEnabled(), count > 0)
  assert(await control(page, '连接设备').isDisabled())
  assert.equal(await control(page, '开始本地留样').count(), 0)
  if (!count) await page.getByText(/未发现设备。请检查鞋垫/).waitFor()
  assert.deepEqual(files(run), [], 'Scanning must not create sample data')
  run.log('ble-scan', { count, connected: false, sampling: false })
  await capture(run, page, '44-ble-complete')
  await page.setViewportSize({ width: 900, height: 560 })
  await capture(run, page, '45-ble-compact')
  assert(await page.getByRole('main').evaluate((el) => el.scrollWidth <= el.clientWidth))
  await scan()
  await shutdown(run, session, { viaUI: true })
  const restart = await launch(run)
  assert.notEqual(restart.meta.instance, session.meta.instance)
  await atWorkspace(restart, '实时监测')
  assert.deepEqual(files(run), [])
  return restart
}

// These are the two published manual examples, through the real read-only
// text inspector. Do not feed fixtures to a port or an application subscription.
export async function receiver(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '查看设备')
  await click(run, page, '串口')
  await click(run, page, '核对串口文本')
  const inspector = page.getByRole('dialog', { name: '离线文本核对' })
  const input = inspector.getByRole('textbox', { name: '串口原文' })
  const output = inspector.getByRole('region', { name: '文本核对结果' })
  const [wireL, wireR] = readFileSync(new URL('./fixtures/rf-bm-2642.txt', import.meta.url), 'utf8').trim().split(/\r?\n/)
  assert(wireL.startsWith('L,') && wireR.startsWith('R,'))
  assert(await control(page, '核对文本').isDisabled())
  const check = async (text) => {
    run.log('inspect-offline-text', { source: 'manual / validation cases', lines: text.split('\n').length })
    await input.fill(text)
    await output.waitFor({ state: 'hidden' })
    await click(run, page, '核对文本')
    await output.waitFor()
  }
  await check([wireR, wireR, 'RATE=100', wireL, 'OK RATE=50', 'ERR RATE'].join('\n'))
  assert.match(await output.innerText(), /调频回复 3 · 异常 0/)
  assert.match(await output.innerText(), /左脚对应 R 报文，右脚对应 L 报文/)
  for (const [side, count] of [['左脚', 2], ['右脚', 1]]) {
    const region = output.getByRole('region', { name: side + '诊断' })
    assert((await region.innerText()).includes(count + ' 行'))
    assert((await region.innerText()).includes('3.87 V'))
  }
  const cells = (name, side) => output.getByRole('table', { name }).getByRole('row', { name: new RegExp(side) }).getByRole('cell').allTextContents()
  for (const [side, line] of [['左脚',wireR], ['右脚',wireL]]) {
    assert.deepEqual(await cells('六轴原始信号', side), line.split(',').slice(1,7))
    assert.deepEqual(await cells('FSR 原始电压（V）', side), line.split(',').slice(7,13))
  }
  assert.doesNotMatch(await output.innerText(), /Hz|kPa|%|kg/)
  await capture(run, page, '50-receiver-text')
  await check([wireL.replace('3.274212','NaN'),wireR.replace('3.282271',''),wireL].join('\n'))
  assert.match(await output.innerText(), /异常 2/)
  assert.match(await output.innerText(), /存在空字段/)
  assert.match(await output.getByRole('region', { name: '左脚诊断' }).innerText(), /无有效行/)
  assert.match(await output.getByRole('region', { name: '右脚诊断' }).innerText(), /3\.87 V/)
  assert.deepEqual(await cells('FSR 原始电压（V）', '右脚'), wireL.split(',').slice(7,13))
  await capture(run, page, '51-receiver-recovery')
  const original = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  await page.setViewportSize({ width: 900, height: 560 })
  assert(await inspector.evaluate((el) => el.scrollWidth <= el.clientWidth))
  await capture(run, page, '52-receiver-compact')
  await page.setViewportSize(original)
  // Pasted text has explicit line boundaries. A missing tag on its first
  // row remains an error even when the next row is a valid observation.
  await check([wireL.slice(2), wireR].join('\n'))
  assert.match(await output.innerText(), /足侧须为 L 或 R/)
  assert.match(await output.innerText(), /异常 1/)
  assert.match(await output.getByRole('region', { name: '右脚诊断' }).innerText(), /无有效行/)
  assert.deepEqual(await cells('FSR 原始电压（V）', '左脚'), wireR.split(',').slice(7,13))
  await capture(run, page, '56-receiver-missing-side')
  // A paste cannot establish a live two-foot burst. Only standalone rows count.
  await check([wireL, wireR, wireL.slice(0,9) + wireR, wireR, wireL.slice(9)].join('\n'))
  assert.match(await output.innerText(), /异常 2/)
  assert.match(await output.innerText(), /足侧须为 L 或 R/)
  assert.match(await output.getByRole('region', { name: '左脚诊断' }).innerText(), /2 行/)
  assert.match(await output.getByRole('region', { name: '右脚诊断' }).innerText(), /1 行/)
  await capture(run, page, '57-receiver-interleaved-text')
  await check([wireR.replace(',-0.980713', ',7,-0.980713'), wireL.slice(1), wireL, wireR].join('\n'))
  assert.match(await output.innerText(), /异常 2/)
  assert.match(await output.innerText(), /足侧须为 L 或 R/)
  assert.doesNotMatch(await output.innerText(), /核验已锁定|串口报文 · 仅供诊断/)
  for (const [side, line] of [['左脚',wireR], ['右脚',wireL]]) {
    assert.match(await output.getByRole('region', { name: side + '诊断' }).innerText(), /1 行/)
    assert.deepEqual(await cells('FSR 原始电压（V）', side), line.split(',').slice(7,13))
  }
  await capture(run, page, '58-receiver-empty-tag')
  await check([wireL, wireR.replace('-0.980713', '-0980713'), wireL.replace('3.274212', '3274212'),
    wireR, wireL.replace('3.87', '87')].join('\n'))
  assert.match(await output.innerText(), /异常 3/)
  assert.match(await output.innerText(), /小数格式异常/)
  for (const [side, line] of [['左脚', wireR], ['右脚', wireL]]) {
    assert.match(await output.getByRole('region', { name: side + '诊断' }).innerText(), /1 行/)
    assert.deepEqual(await cells('六轴原始信号', side), line.split(',').slice(1,7))
    assert.deepEqual(await cells('FSR 原始电压（V）', side), line.split(',').slice(7,13))
    assert.match(await output.getByRole('region', { name: side + '诊断' }).innerText(), /3\.87 V/)
  }
  await capture(run, page, '59-receiver-damaged-decimals')
  await check(wireL.split(',').slice(1,13).join(','))
  assert.match(await output.innerText(), /旧版 12 字段行/)
  // Untrusted pasted text stays in the editor. It cannot create DOM content,
  // attach to a device or grant a one-shot rate command.
  const origin = page.url()
  await check('<strong id="external-result">检查</strong>\nRATE=50\nOK RATE=50')
  assert.equal(await page.locator('#external-result').count(), 0)
  assert.match(await output.innerText(), /调频回复 2 · 异常 1/)
  assert.doesNotMatch(await output.innerText(), /external-result/)
  assert.equal(page.url(), origin)
  assert.equal(page.context().pages().length, 1)
  assert.deepEqual(files(run), [])
  await capture(run, page, '55-text-only')
  await page.keyboard.press('Escape')
  await inspector.waitFor({ state: 'hidden' })
  await click(run, page, '核对串口文本')
  assert.equal(await input.inputValue(), '')
  assert.equal(await output.count(), 0)
  await click(run, page, '关闭文本核对')
  const toggle = page.getByText('逐脚采样率', { exact: true })
  await toggle.click()
  assert(await page.getByText(/^调频目标\s*未确认$/).isVisible())
  const rateInput = page.getByRole('spinbutton', { name: '期望采样率 (Hz)' })
  const guard = page.getByRole('checkbox', { name: /只有目标鞋垫供电/ })
  const rateStatus = page.getByRole('status', { name: '调频状态' })
  assert.match(await rateStatus.innerText(), /先确认单脚有效数据/)
  assert.equal(await rateInput.inputValue(), '100')
  for (const value of ['0','101','1.5','1','50','100']) {
    await rateInput.fill(value)
    const invalid = ['0','101','1.5'].includes(value)
    assert.equal(await rateInput.getAttribute('aria-invalid'), String(invalid))
    assert.equal(await page.getByText(/采样率须为/).count(), Number(invalid))
    assert(await guard.isDisabled())
    assert(await control(page, '查询采样率').isDisabled())
    assert(await control(page, '设置采样率').isDisabled())
    run.log('rate-editor', { value, invalid, noDevice: true })
    await control(page, '设置采样率').scrollIntoViewIfNeeded()
    if (value === '101') await capture(run, page, '53-rate-invalid')
  }
  await capture(run, page, '54-rate-no-source')
  await toggle.click()
  await click(run, page, '实时监测')
  await atWorkspace(session, '实时监测')
  assert.deepEqual(files(run), [])
}

export async function graphics(run, session) {
  const before = files(run)
  await shutdown(run, session, { viaUI: true })
  const restart = await launch(run, { basic: true })
  assert.notEqual(restart.meta.instance, session.meta.instance)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  assert.match(await page.getByRole('status', { name: '图形模式' }).innerText(), /基础图形模式/)
  const capabilities = await page.evaluate(() => ({
    webgl: !!document.createElement('canvas').getContext('webgl2'),
    canvas: !!document.createElement('canvas').getContext('2d'),
    page: location.origin,
  }))
  run.log('graphics-check', capabilities)
  assert.deepEqual(capabilities, { webgl: false, canvas: true, page: 'http://tauri.localhost' })
  assert(run.data.includes('独立配置'))
  await capture(run, page, '60-basic')
  await click(run, page, '查看设备')
  await atWorkspace(restart, '设备管理')
  await page.getByText('串口接收器', { exact: true }).waitFor()
  await capture(run, page, '61-basic-devices')
  await click(run, page, '历史记录')
  await atWorkspace(restart, '历史记录')
  await click(run, page, '实时监测')
  await page.context().setOffline(true)
  await page.reload({ waitUntil: 'domcontentloaded' })
  await atWorkspace(restart, '实时监测')
  await page.getByRole('status', { name: '图形模式' }).waitFor()
  await page.context().setOffline(false)
  assert.deepEqual(files(run), before)
  await capture(run, page, '62-basic-reload')
  return restart
}

export async function sampling(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '设备管理')
  await click(run, page, '串口')
  await click(run, page, '准备留样')
  const panel = page.getByRole('region', { name: '串口原始留样' })
  const modes = panel.getByRole('group', { name: '留样方式' })
  const condition = panel.getByRole('status', { name: '留样条件' })
  const confirmation = panel.getByRole('checkbox')
  const hardware = panel.getByRole('textbox', { name: '硬件版本' })
  const firmware = panel.getByRole('textbox', { name: '固件版本' })
  assert.equal(await modes.locator('[aria-pressed="true"]').count(), 0)
  assert(await confirmation.isDisabled())
  assert(await control(page, '开始串口留样').isDisabled())
  assert.equal(await control(page, '打开留样目录').count(), 0)
  await panel.getByText(join(run.data, 'diagnostics'), { exact: true }).waitFor()
  await capture(run, page, '70-sample-options')
  for (const [name, hint] of [
    ['右脚六点', '只给右脚供电，核对 L 报文'], ['左脚六点', '只给左脚供电，核对 R 报文'],
    ['双足同口', '同时收到 L 和 R'], ['排查原文', '文件标为不完整'],
  ]) {
    await click(run, page, name)
    assert.equal(await control(page, name).getAttribute('aria-pressed'), 'true')
    assert.equal(await modes.locator('[aria-pressed="true"]').count(), 1)
    assert((await panel.innerText()).includes(hint))
    assert.match(await condition.innerText(), /先连接主机串口/)
    assert(await confirmation.isDisabled())
    assert(await control(page, name === '排查原文' ? '开始保留原文' : '开始串口留样').isDisabled())
    // The collapsed instructions describe a successful save. Verify the
    // actual receipt region and live controls separately from this help text.
    assert.doesNotMatch(await panel.ariaSnapshot(), /已保存并回读|留样中|已保留不完整片段/)
    assert.equal(await panel.getByRole('region', { name: '本次运行的串口留样', includeHidden: true }).count(), 0)
    assert.equal(await panel.getByRole('button', { name: /^停止并/ }).count(), 0)
    assert.deepEqual(files(run), [])
    if (name === '双足同口') await capture(run, page, '71-sample-both')
    if (name === '排查原文') {
      assert.match(await panel.innerText(), /首次冲突和前一条异常的脱敏结构/)
      assert.match(await confirmation.ariaSnapshot(), /同意保留排查片段和脱敏结构/)
      await capture(run, page, '75-sample-raw')
    }
  }
  await hardware.fill('not/a/version')
  assert.equal(await hardware.getAttribute('aria-invalid'), 'true')
  await panel.getByRole('alert').filter({ hasText: '请勿填写地址' }).waitFor()
  await hardware.fill('RF-BM-2642')
  await firmware.fill('0000.0000.0000')
  assert.equal(await firmware.getAttribute('aria-invalid'), 'true')
  await capture(run, page, '72-sample-metadata')
  await firmware.fill('v4.0')
  assert.equal(await panel.getByRole('alert').count(), 0)
  assert.equal(await firmware.getAttribute('maxlength'), '32')
  await click(run, page, '右脚六点')
  await panel.getByText('如何按压和保存', { exact: true }).click()
  await panel.getByText(/点位顺序不代表 FSR/).waitFor()
  await capture(run, page, '73-sample-guide')
  const viewport = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  await page.setViewportSize({ width: 900, height: 560 })
  await control(page, '开始串口留样').scrollIntoViewIfNeeded()
  await capture(run, page, '74-sample-compact')
  assert(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth))
  assert(await page.getByRole('main').evaluate((el) => el.scrollWidth <= el.clientWidth))
  await page.setViewportSize(viewport)
  await click(run, page, '收起留样')
  await modes.waitFor({ state: 'hidden' })
  await click(run, page, '蓝牙')
  await click(run, page, '串口')
  await click(run, page, '准备留样')
  assert.equal(await hardware.inputValue(), '')
  assert.equal(await firmware.inputValue(), '')
  assert.equal(await modes.locator('[aria-pressed="true"]').count(), 0)
  assert(await control(page, '开始串口留样').isDisabled())
  await click(run, page, '实时监测')
  await atWorkspace(session, '实时监测')
  assert.deepEqual(files(run), [], 'No device, no diagnostic file or trial')
  run.log('sample-guards', { opened: false, sampling: false, hardwareVerified: false })
}

export async function binding(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '设备管理')
  await click(run, page, '串口')
  await click(run, page, '核对串口文本')
  const input = page.getByRole('textbox', { name: '串口原文' })
  const rows = readFileSync(new URL('./fixtures/rf-bm-2642.txt', import.meta.url), 'utf8')
  await input.fill(rows)
  await click(run, page, '核对文本')
  await page.getByRole('region', { name: '文本核对结果' }).waitFor()
  await click(run, page, '关闭文本核对')
  const original = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  const view = page.getByRole('dialog', { name: '足侧与通道核验' })
  for (const source of ['串口', '蓝牙']) {
    await click(run, page, source)
    await click(run, page, '足侧与通道核验')
    await view.getByText(source + ' · 双脚未就绪', { exact: true }).waitFor()
    assert.doesNotMatch(await view.innerText(), /已核验|Hz|[0-9] V|已保存/)
    for (const side of ['左脚', '右脚']) {
      const panel = view.getByRole('region', { name: side + '通道' })
      await panel.getByText('未连接', { exact: true }).waitFor()
      assert(await control(panel, side + '空载开始核验').isDisabled())
      assert.equal(await control(panel, '确认' + side + '并保存').count(), 0)
      for (let n = 1; n <= 6; n++) {
        const point = control(panel, side + ' P' + n)
        assert(await point.isDisabled())
        assert.equal(await point.getAttribute('aria-pressed'), 'false')
        assert.match(await point.innerText(), /—/)
      }
    }
    assert(await view.evaluate((el) => el.scrollWidth <= el.clientWidth))
    if (source === '串口') {
      await capture(run, page, '90-binding-serial')
      await page.keyboard.press('Escape')
      await page.setViewportSize({ width: 900, height: 560 })
    } else {
      await capture(run, page, '91-binding-ble')
      await click(run, page, '关闭核验')
    }
    await view.waitFor({ state: 'hidden' })
  }
  await page.setViewportSize(original)
  await click(run, page, '实时监测')
  await atWorkspace(session, '实时监测')
  assert.deepEqual(files(run), [], 'Pasted lines must never grant a live binding or create a receipt')
  run.log('binding', { transports: 2, channelsPerSide: 6, verified: false, hardwareVerified: false })
}

export async function calibration(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '设备管理')
  const original = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  const view = page.getByRole('dialog', { name: '压力归零与 IMU 校准' })
  for (const source of ['串口', '蓝牙']) {
    await click(run, page, source)
    await click(run, page, '归零与校准')
    await view.waitFor()
    for (const side of ['左脚', '右脚']) {
      const panel = view.getByRole('region', { name: side + '校准' })
      assert.equal(await panel.getByText('未校准', { exact: true }).count(), 2)
      assert.match(await panel.innerText(), /校准期间请勿触碰。检测到晃动后需静止重试/)
      for (const action of ['压力归零', 'IMU 校准']) {
        assert(await control(panel, side + action).isDisabled())
      }
    }
    assert.match(await view.innerText(), /未做物理负载标定/)
    assert.doesNotMatch(await view.innerText(), /已校准|版本 |[0-9] V/)
    assert(await view.evaluate((el) => el.scrollWidth <= el.clientWidth))
    if (source === '串口') {
      await capture(run, page, '92-calibration-serial')
      await page.keyboard.press('Escape')
      await page.setViewportSize({ width: 900, height: 560 })
    } else {
      await capture(run, page, '93-calibration-ble')
      await click(run, page, '关闭校准')
    }
    await view.waitFor({ state: 'hidden' })
  }
  await page.setViewportSize(original)
  await click(run, page, '实时监测')
  await atWorkspace(session, '实时监测')
  assert.deepEqual(files(run), [])
  run.log('calibration', { transports: 2, references: 0, hardwareVerified: false })
}

export async function trial(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '新建试次')
  const view = page.getByRole('dialog', { name: '新建试次' })
  const subject = view.getByLabel('受试者编号', { exact: true })
  const number = view.getByLabel('试次编号', { exact: true })
  await subject.fill('0012')
  await view.getByLabel('动作类型', { exact: true }).fill('平地步行')
  await number.fill('03')
  await click(run, view, '增大试次编号')
  assert.equal(await number.inputValue(), '04')
  await click(run, view, '减小试次编号')
  assert.equal(await number.inputValue(), '03')
  await view.getByLabel('备注', { exact: true }).fill('单脚复测')
  assert.equal(await control(view, '右脚').getAttribute('aria-pressed'), 'true')
  const raw = view.getByRole('checkbox', { name: '仅采集原始数据' })
  assert(!await raw.isChecked())
  await raw.check()
  await click(run, view, '预检')
  await view.getByRole('alert').filter({ hasText: '请连接所选脚' }).waitFor()
  assert(await control(view, '开始采集').isDisabled())
  assert.equal(await subject.inputValue(), '0012')
  assert.equal(await number.inputValue(), '03')
  assert.deepEqual(files(run), [])
  await capture(run, page, '94-trial-preflight')
  await click(run, view, '设备管理')
  await atWorkspace(session, '设备管理')
  await click(run, page, '实时监测')
  await click(run, page, '继续填写试次')
  await view.getByText(/先在设备管理完成/).waitFor()
  assert.equal(await subject.inputValue(), '0012')
  assert.equal(await number.inputValue(), '03')
  assert(await raw.isChecked())
  await click(run, view, '左脚')
  assert.equal(await control(view, '左脚').getAttribute('aria-pressed'), 'true')
  const size = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  await page.setViewportSize({ width: 900, height: 560 })
  assert(await view.evaluate((el) => el.scrollWidth <= el.clientWidth))
  await click(run, view, '预检')
  await view.getByRole('alert').filter({ hasText: '请连接所选脚' }).waitFor()
  assert(await control(view, '开始采集').evaluate((button) => {
    const box = button.getBoundingClientRect()
    return box.top >= 0 && box.bottom <= innerHeight
      && button.contains(document.elementFromPoint(box.left + box.width / 2, box.bottom - 3))
  }), 'The complete start button should be visible at 900 × 560')
  await capture(run, page, '95-trial-compact')
  await click(run, view, '取消')
  await view.waitFor({ state: 'hidden' })
  await page.setViewportSize(size)
  await click(run, page, '新建试次')
  await subject.waitFor()
  assert.equal(await subject.inputValue(), '')
  assert(!await raw.isChecked())
  await page.keyboard.press('Escape')
  await view.waitFor({ state: 'hidden' })
  await click(run, page, '历史记录')
  await page.getByText('暂无实验记录', { exact: true }).waitFor()
  await click(run, page, '返回实时监测')
  await atWorkspace(session, '实时监测')
  assert.deepEqual(files(run), [], 'Preflight, cancellation and navigation must not create a trial')
  run.log('trial', { preflight: 'no-device', records: 0, hardwareVerified: false })
}

export async function review(run, session) {
  const { page } = session
  await atWorkspace(session, '实时监测')
  await click(run, page, '设备管理')
  await click(run, page, '蓝牙')
  await click(run, page, '还原蓝牙留样')
  const view = page.getByRole('dialog', { name: '蓝牙留样还原' })
  const select = view.getByRole('combobox', { name: '蓝牙留样文件' })
  const submit = '按 14 字段还原'
  await view.getByText('暂无完整蓝牙留样', { exact: true }).waitFor({ state: 'attached' })
  assert(await select.isDisabled() && await control(view, submit).isDisabled())
  assert(!files(run).includes('diagnostics'))
  await page.keyboard.press('Escape')
  await view.waitFor({ state: 'hidden' })
  const fixture = reviewFiles(run)
  await click(run, page, '还原蓝牙留样')
  await select.selectOption(fixture.bad)
  assert.equal(await select.locator('option:not([disabled])').count(), 2)
  await click(run, view, submit)
  await view.getByRole('alert').filter({ hasText: '无法核实' }).waitFor()
  await capture(run, page, '80-review-invalid')
  await select.selectOption(fixture.id)
  await click(run, view, submit)
  const stats = view.getByRole('status', { name: '还原统计' })
  await stats.filter({ hasText: /13 条通知 · 259 帧 · 异常 2 · 连接提示 1 · 调频回复 0/ }).waitFor()
  const volts = view.getByRole('table', { name: '六路原始电压' })
  const imu = view.getByRole('table', { name: '六轴原始信号' })
  assert.deepEqual(await volts.getByRole('columnheader').allTextContents(),
    Array.from({ length: 6 }, (_, i) => 'P' + (i + 1) + ' (V)'))
  assert.deepEqual(await imu.getByRole('columnheader').allTextContents(),
    ['AX (g)', 'AY (g)', 'AZ (g)', 'GX (°/s)', 'GY (°/s)', 'GZ (°/s)'])
  const values = fixture.first.split(',')
  assert.deepEqual(await volts.getByRole('cell').allTextContents(), values.slice(7, 13))
  assert.deepEqual(await imu.getByRole('cell').allTextContents(), values.slice(1, 7))
  assert.equal(await view.locator('code').innerText(), fixture.first + '\\r\\n')
  const text = await view.innerText()
  assert.match(text, /留样选择 · 右脚/)
  assert.match(text, /第 1 行 · 跨标记 · 报文 L/)
  assert.match(text, /原文第 2 行 · 通知/)
  assert.match(text, /电池 3.87 V/)
  assert.match(text, /9007199254740993–9007199254740994 · 记录 5 · 块内第 1 行 · rxNs 4000000 · unixMs 1800000000004/)
  assert.doesNotMatch(text, /kPa|\bkg\b|\bN\b/)
  await capture(run, page, '81-review-data')
  await click(run, view, '下一行')
  await view.getByText(/第 2 行 · 第 1 点按下/).waitFor()
  await view.getByText(/块内第 2 行 · rxNs 4000000/).waitFor()
  await click(run, view, '下一异常行')
  await view.getByRole('alert').filter({ hasText: '字段数不等于 14' }).waitFor()
  assert.equal(await view.getByRole('table').count(), 0)
  await capture(run, page, '82-review-error')
  await click(run, view, '下一异常行')
  await view.getByText(/第 260 行/).waitFor()
  await view.getByRole('alert').filter({ hasText: '未知提示或文本' }).waitFor()
  await click(run, view, '下一行')
  await view.getByText(/第 261 行/).waitFor()
  assert(await control(view, '下一行').isDisabled())
  assert.deepEqual(await volts.getByRole('cell').allTextContents(), values.slice(7, 13))
  await view.getByRole('spinbutton', { name: '留样行号' }).fill('257')
  await click(run, view, '跳转')
  await click(run, view, '上一行')
  await view.getByText(/第 256 行/).waitFor()
  await view.getByRole('combobox', { name: '跳到标记后首帧' }).selectOption({ label: '第 1 点按下' })
  await view.getByText(/第 2 行 · 第 1 点按下/).waitFor()
  const size = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  await page.setViewportSize({ width: 900, height: 560 })
  await capture(run, page, '83-review-compact')
  assert(await view.evaluate((el) => el.scrollWidth <= el.clientWidth))
  await page.setViewportSize(size)
  await view.locator('summary').click()
  await view.getByText('留样 T04-' + fixture.id + '.jsonl', { exact: true }).waitFor()
  await select.selectOption(fixture.bad)
  assert.equal(await view.getByRole('table').count(), 0)
  await click(run, view, '关闭留样还原')
  await view.waitFor({ state: 'hidden' })
  await page.getByRole('status', { name: '扫描状态' }).filter({ hasText: '等待扫描' }).waitFor()
  await click(run, page, '实时监测')
  await atWorkspace(session, '实时监测')
  assert.equal(readFileSync(fixture.path, 'utf8'), fixture.text)
  run.log('review', { fixture: 'rf-bm-2642', frames: 259, invalid: 2, hardwareVerified: false })
}

export async function history(run, session) {
  await shutdown(run, session, { viaUI: true })
  assert(!files(run).includes('catalog.sqlite'))
  const { trialFiles } = await import('./fixtures/trial-review.mjs')
  const example = trialFiles(run)
  const original = [example.catalog, example.part].map((file) => readFileSync(file))
  const restart = await launch(run)
  const { page } = restart
  assert.notEqual(restart.meta.instance, session.meta.instance)
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  const summary = page.getByRole('region', { name: '最近试次' })
  await summary.getByRole('heading', { name: '0012 · 平地步行 · 试次 03' }).waitFor()
  const text = await summary.innerText()
  assert(text.includes(example.folder))
  assert.match(text, /右脚 · 左脚未采集/)
  assert.match(text, /说明书样例，仅供离线复核/)
  assert.match(text, /原始标签 L/)
  assert.match(text, /设备时间 未提供 · 设备序号 未提供/)
  assert.doesNotMatch(text, /步数|占比|kPa/)
  const rows = summary.getByRole('table', { name: '单脚原始数据' }).getByRole('row')
  assert.equal(await rows.count(), 51)
  const cells = (i) => rows.nth(i).getByRole('cell').allTextContents()
  const first = await cells(1)
  const second = await cells(2)
  assert.deepEqual(first.slice(0, 4), ['1', second[1], '0.018000000', '1'])
  assert.deepEqual(second.slice(2, 4), ['0.018000000', '2'])
  const v = example.values
  assert.deepEqual(first.slice(4).map(Number), [...v.slice(6, 12), ...v.slice(0, 6), v[12]])
  assert.equal(await summary.locator('code').innerText(), example.first + '\\r\\n')
  await capture(run, page, '96-history')
  await click(run, summary, '本页图表')
  assert(await control(summary, '传感点').isDisabled())
  assert(await control(summary, '热力图').isDisabled())
  assert.equal(await summary.locator('.diagram').count(), 0)
  await summary.getByText('点位未核对 · 仅通道').waitFor()
  await summary.getByLabel('信号类型', { exact: true }).selectOption('relative')
  await summary.getByText('等待已归零的有效数据').waitFor()
  await click(run, summary, '收起图表')
  await click(run, summary, '下一页原始数据')
  await control(summary, '51').waitFor()
  assert.equal(await rows.count(), 2)
  assert(await control(summary, '下一页原始数据').isDisabled())
  await click(run, summary, '上一页原始数据')
  await click(run, summary, '2')
  await summary.getByText(/第 2 条 · 设备时间/).waitFor()
  await click(run, summary, '再采一次')
  const view = page.getByRole('dialog', { name: '新建试次' })
  await view.getByText(/离线复核/).waitFor()
  assert.equal(await view.getByLabel('受试者编号', { exact: true }).inputValue(), '0012')
  const number = view.getByLabel('试次编号', { exact: true })
  assert.equal(await number.inputValue(), '04')
  assert.equal(await view.getByLabel('备注', { exact: true }).inputValue(), '')
  assert(!await view.getByRole('checkbox', { name: '仅采集原始数据' }).isChecked())
  await number.fill('03')
  await click(run, view, '预检')
  await view.getByRole('alert').filter({ hasText: '已有该试次编号' }).waitFor()
  await capture(run, page, '97-history-duplicate')
  await click(run, view, '改为 04')
  assert.equal(await number.inputValue(), '04')
  await click(run, view, '取消')
  assert.deepEqual([example.catalog, example.part].map((file) => readFileSync(file)), original)
  run.log('history', { fixture: 'rf-bm-2642', rows: 51, readOnly: true, hardwareVerified: false })
  return restart
}

export async function dual(run, session) {
  const base = session.page
  await click(run, base, '实时监测')
  await atWorkspace(session, '实时监测')
  await click(run, base, '核对点位')
  const layout = base.getByRole('dialog', { name: '核对鞋垫点位' })
  await layout.getByText(/273 mm.*95.5 mm/).waitFor()
  await layout.getByText(/六点核验后默认按原图纸预览/).waitFor()
  for (const foot of ['左脚', '右脚']) {
    assert(await control(layout, '确认' + foot + '与图一致').isDisabled())
    assert.equal(await layout.getByRole('img', { name: foot + '六点位置' }).locator('circle').count(), 6)
  }
  await capture(run, base, '98-layout')
  await base.keyboard.press('Escape')
  await layout.waitFor({ state: 'hidden' })
  assert(await control(base, '核对点位').evaluate((b) => document.activeElement === b))
  await click(run, base, '新建试次')
  const form = base.getByRole('dialog', { name: '新建试次' })
  await form.getByLabel('受试者编号', { exact: true }).fill('双脚预检')
  await click(run, form, '双脚')
  await form.getByText(/双脚并发录制待实机核对/).waitFor()
  assert.equal(await form.getByText(/先在设备管理完成/).count(), 2)
  await form.getByRole('checkbox', { name: '仅采集原始数据' }).check()
  await click(run, form, '预检')
  await form.getByRole('alert').filter({ hasText: '请连接所选脚' }).waitFor()
  assert(await control(form, '开始采集').isDisabled())
  await capture(run, base, '99-dual-preflight')
  await click(run, form, '取消')
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  const example = dualFiles(run)
  const original = [example.catalog, example.part].map((file) => readFileSync(file))
  const restart = await launch(run)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  const summary = page.getByRole('region', { name: '最近试次' })
  await summary.getByText('左脚 20 帧', { exact: true }).waitFor()
  await summary.getByText('右脚 40 帧', { exact: true }).waitFor()
  await summary.getByText(/左脚 20 帧.*图纸暂用/).waitFor()
  await summary.getByText(/右脚 40 帧.*实物已核对/).waitFor()
  const rows = summary.getByRole('table', { name: '双脚原始数据' }).getByRole('row')
  const cells = (i) => rows.nth(i).getByRole('cell').allTextContents()
  const first = await cells(1)
  assert.deepEqual(first.slice(0,3), ['1', '左脚', '1'])
  assert.deepEqual((await cells(2)).slice(0,5), ['2', '右脚', '1', first[3], first[4]])
  assert.deepEqual((await cells(3)).slice(0,5), ['3', '右脚', '2', first[3], first[4]])
  assert.equal(await summary.locator('code').innerText(), example.lines[1] + '\\r\\n')
  await click(run, summary, '本页图表')
  const board = summary.locator('.signals')
  const left = board.getByRole('region', { name: '左脚读数' })
  const right = board.getByRole('region', { name: '右脚读数' })
  await left.getByText('图纸暂用 · 实物未核对', { exact: true }).waitFor()
  await right.getByText('实物已核对', { exact: true }).waitFor()
  await board.getByText('不可用', { exact: true }).waitFor()
  assert.doesNotMatch(await board.innerText(), /%|kPa/)
  const chart = board.getByRole('region', { name: '通道曲线' })
  assert(await control(chart, '隐藏曲线').evaluate((button) => button.getBoundingClientRect().height < 60))
  const select = (name, value) => chart.getByLabel(name, { exact: true }).selectOption(value)
  const lanes = () => chart.locator('path[aria-label]').evaluateAll((paths) => paths.map((p) => p.ariaLabel))
  await board.scrollIntoViewIfNeeded()
  assert.deepEqual(await lanes(), ['左脚 17 帧', '右脚 33 帧'])
  assert.equal(await board.getByRole('img', { name: /六点位置/ }).count(), 2)
  const status = board.getByRole('region', { name: '分脚接收状态' })
  await status.getByText('六轴原值').click()
  for (const line of example.lines) {
    const values = line.split(',').slice(1, 7)
    assert((await status.innerText()).includes(values.slice(0, 3).join(' / ')))
    assert((await status.innerText()).includes(values.slice(3).join(' / ')))
  }
  await status.getByText('六轴原值').click()
  await capture(run, page, '100-dual-points')
  await click(run, board, '热力图')
  assert(await left.getByText('图纸暂用 · 实物未核对', { exact: true }).isVisible())
  assert(await right.getByText('实物已核对', { exact: true }).isVisible())
  await board.getByText(/轮廓内插值仅用于显示/).waitFor()
  assert.equal(await board.getByRole('img', { name: /相对压降热力图/ }).count(), 2)
  assert(await board.locator('canvas').evaluateAll((canvases) => canvases.length === 2 &&
    canvases.every((c) => c.getContext('2d').getImageData(48, 140, 1, 1).data[3] === 255)))
  await select('曲线时间窗', '5')
  assert.deepEqual(await lanes(), ['左脚 13 帧', '右脚 25 帧'])
  await select('曲线通道', '6')
  await select('曲线足侧', 'R')
  assert.deepEqual(await lanes(), ['右脚 25 帧'])
  await capture(run, page, '101-dual-heat')
  await select('信号类型', 'acceleration')
  await select('曲线通道', '3')
  await chart.getByRole('img', { name: 'Z曲线，单位 g' }).waitFor()
  await select('信号类型', 'gyro')
  await chart.getByRole('img', { name: 'Z曲线，单位 °/s' }).waitFor()
  await select('曲线足侧', 'L')
  await select('曲线时间窗', '30')
  assert.deepEqual(await lanes(), ['左脚 17 帧'])
  await click(run, chart, '隐藏曲线')
  await chart.getByText(/本页观测保留原序/).waitFor()
  await click(run, chart, '显示曲线')
  await select('曲线足侧', 'both')
  await select('信号类型', 'voltage')
  await select('曲线时间窗', '10')
  assert.deepEqual(await lanes(), ['左脚 17 帧', '右脚 33 帧'])
  assert.deepEqual(await cells(1), first)
  await click(run, summary, '下一页原始数据')
  await control(summary, '51').waitFor()
  assert.deepEqual(await lanes(), ['左脚 3 帧', '右脚 7 帧'])
  assert.deepEqual((await cells(10)).slice(0,3), ['60', '右脚', '40'])
  assert.equal(await summary.locator('code').innerText(), example.lines[0] + '\\r\\n')
  const size = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))
  for (const width of [900, 960, 1100, 1280]) {
    await page.setViewportSize({ width, height: 640 })
    const overflow = await board.evaluate((el) => [el.closest('main'), el, ...el.querySelectorAll('section, table, .filters')]
      .filter((node) => node.scrollWidth > node.clientWidth + 1)
      .map((node) => [node.className || node.tagName, node.clientWidth, node.scrollWidth]))
    assert.deepEqual(overflow, [], 'Board overflow at ' + width + ' ' + JSON.stringify(overflow))
  }
  await page.setViewportSize(size)
  await click(run, summary, '收起图表')
  await click(run, summary, '再采一次')
  const repeat = page.getByRole('dialog', { name: '新建试次' })
  assert.equal(await control(repeat, '双脚').getAttribute('aria-pressed'), 'true')
  await click(run, repeat, '取消')
  assert.deepEqual([example.catalog, example.part].map((file) => readFileSync(file)), original)
  run.log('dual', { fixture: 'rf-bm-2642', rows: [20, 40], readOnly: true, hardwareVerified: false })
  return restart
}

export async function timeline(run, session) {
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  dualFiles(run, true)
  const restart = await launch(run)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  const events = page.getByRole('region', { name: '试次时间轴' })
  await events.getByText('持续 2.000 s', { exact: true }).waitFor()
  await page.getByText('8.000 s', { exact: true }).waitFor()
  const marker = events.locator('.event.mark')
  await marker.getByText('1.600 s', { exact: true }).waitFor()
  await click(run, marker, '定位')
  await page.getByText(/第 12 条 .*第 1 段 .*接纳 13/).waitFor()
  await click(run, events.locator('.event.resume'), '定位')
  await page.getByText(/第 31 条 .*第 2 段 .*接纳 35/).waitFor()
  await click(run, marker, '补备注')
  const editor = page.getByRole('dialog', { name: '标记备注' })
  const note = '转身，确认起点'
  await editor.getByLabel('备注内容').fill(note)
  await click(run, editor, '保存备注')
  await marker.getByText(note).waitFor()
  await page.reload()
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  await marker.getByText(note).waitFor()
  await marker.getByText('1.600 s', { exact: true }).waitFor()
  await capture(run, page, '102-timeline')
  run.log('timeline', { activeMs: 8000, elapsedMs: 10000, segments: 2, hardwareVerified: false })
  return restart
}

export async function continuity(run, session) {
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  dualFiles(run, true, true)
  const restart = await launch(run)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  const events = page.getByRole('region', { name: '试次时间轴' })
  await events.getByText(/右脚接收间隔过长.*4.000 s 至 6.400 s.*缺失帧数 未知/).waitFor()
  await page.getByText(/左脚 20 帧.*有效 8.000 s/).waitFor()
  await page.getByText(/右脚 40 帧.*有效 7.600 s/).waitFor()
  await click(run, events.locator('.event.delay'), '定位')
  await page.getByText(/第 31 条 .*第 2 段 .*接纳 35/).waitFor()
  await capture(run, page, '103-gaps')
  run.log('continuity', { activeMs: 8000, leftMs: 8000, rightMs: 7600, hardwareVerified: false })
  return restart
}

export async function preferences(run, session) {
  const { page } = session
  const prefs = join(run.data, 'preferences.json')
  await click(run, page, '设置')
  const view = dialog(page)
  await click(run, view, '连接与采集')
  const baud = view.getByLabel('默认波特率', { exact: false })
  await baud.fill('0')
  await view.getByRole('alert').filter({ hasText: '波特率' }).waitFor()
  assert(await control(view, '保存').isDisabled())
  await click(run, view, '恢复默认')
  await click(run, view, '显示与外观')
  await view.getByLabel('曲线时间窗').selectOption({ label: '30 秒' })
  await view.getByLabel('刷新间隔').selectOption({ label: '500 ms' })
  await view.getByLabel('足底电压显示').selectOption({ label: '毫伏 (mV)' })
  await click(run, view, '保存与导出')
  await view.getByLabel('默认导出格式').selectOption('xlsx')
  await view.getByLabel('长记录分卷').selectOption('minutes')
  await view.getByLabel('每卷时长').fill('10')
  await capture(run, page, '104-storage')
  await click(run, view, '操作帮助')
  await view.getByText('空载归零与静止校准', { exact: true }).waitFor()
  await click(run, view, '保存')
  await view.waitFor({ state: 'hidden' })
  const saved = get(prefs)
  const option = saved.experiment
  assert.equal(option.seconds, 30)
  assert.equal(option.refreshMs, 500)
  assert.equal(option.millivolts, true)
  assert.equal(option.format, 'xlsx')
  assert.equal(option.autoReconnect, false)
  assert.deepEqual(option.division, { minutes: 10 })
  await shutdown(run, session, { viaUI: true })
  const restart = await launch(run)
  await atWorkspace(restart, '实时监测')
  const current = dialog(restart.page)
  await click(run, restart.page, '设置')
  await current.getByLabel('曲线时间窗').waitFor()
  assert.equal(await current.getByLabel('曲线时间窗').inputValue(), '30')
  await capture(run, restart.page, '105-preferences')
  await click(run, current, '恢复默认')
  await click(run, current, '取消')
  assert.deepEqual(get(prefs), saved)
  await click(run, restart.page, '设置')
  await click(run, current, '恢复默认')
  await click(run, current, '保存')
  await current.waitFor({ state: 'hidden' })
  assert.deepEqual(get(prefs), { appearance: 'system' })
  run.log('preferences', { restart: true, hardwareVerified: false })
  return restart
}

export async function playback(run, session) {
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  dualFiles(run, true, false, '04')
  const example = dualFiles(run, true, true, '05')
  const external = join(example.part, '..', '外部参考.txt')
  writeFileSync(external, 'external', 'utf8')
  const original = readFileSync(example.part)
  const restart = await launch(run)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  const library = page.getByRole('region', { name: '历史检索' })
  const player = page.getByRole('region', { name: '离线回放' })
  await page.getByRole('heading', { name: /试次 05/ }).waitFor()
  await library.getByLabel('试次号').fill('04')
  await click(run, library, '查找')
  await page.getByRole('heading', { name: /试次 04/ }).waitFor()
  await click(run, library, '清空筛选')
  await page.getByRole('heading', { name: /试次 05/ }).waitFor()
  const position = player.getByRole('status', { name: '游标位置' })
  for (const [step, n] of [['下一样本', 1], ['下一样本', 2], ['上一样本', 1]]) {
    await click(run, player, step)
    await position.filter({ hasText: '游标记录 ' + n }).waitFor()
  }
  await player.getByLabel('跳转秒数').fill('5')
  await click(run, player, '跳转 (s)')
  await position.filter({ hasText: '暂停区间' }).waitFor()
  await click(run, player, '显示回放图表')
  await player.getByRole('region', { name: '左脚读数' }).waitFor()
  await click(run, player, '清除回放图表')
  await player.getByLabel('回放倍速').selectOption('2')
  await click(run, player, '播放')
  await click(run, player, '暂停回放')
  await click(run, player, '回到起点')
  const stats = player.getByRole('status', { name: '选段摘要' })
  const slice = async (a, b) => {
    await player.getByLabel('起点 (s)', { exact: true }).fill(a)
    await player.getByLabel('终点 (s)', { exact: true }).fill(b)
    await click(run, player, '应用选段')
  }
  await slice('4', '4')
  await player.getByRole('alert').waitFor()
  await slice('0', '4')
  await stats.filter({ hasText: /左 9 帧.*右 18 帧.*1 个标记/ }).waitFor()
  await slice('4', '10.000000001')
  await stats.filter({ hasText: /左 11 帧.*右 22 帧.*1 处缺口/ }).waitFor()
  await player.scrollIntoViewIfNeeded()
  await capture(run, page, '106-playback')
  await click(run, player, '清除选区')
  assert(!await stats.isVisible())
  await click(run, library, '删除试次')
  const confirm = page.getByRole('dialog', { name: '删除所选试次？' })
  await confirm.getByText(/文档样例.*试次 05/).waitFor()
  await click(run, confirm, '取消')
  assert.deepEqual(readFileSync(example.part), original)
  await click(run, library, '删除试次')
  await capture(run, page, '107-removal')
  await click(run, confirm, '确认删除整场')
  await library.getByText(/已从历史移除/).waitFor()
  assert.equal(readFileSync(external, 'utf8'), 'external')
  await page.getByRole('heading', { name: /试次 04/ }).waitFor()
  run.log('playback', { adjacent: [27, 33], tiedRows: true, preservedExternal: true, hardwareVerified: false })
  return restart
}

async function csv(run, session) {
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  const example = dualFiles(run, true, true, '06')
  const original = readFileSync(example.part)
  const restart = await launch(run)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  await page.getByRole('heading', { name: /试次 06/ }).waitFor()
  const player = page.getByRole('region', { name: '离线回放' })
  await player.getByLabel('起点 (s)', { exact: true }).fill('5')
  await player.getByLabel('终点 (s)', { exact: true }).fill('10.000000001')
  await click(run, player, '应用选段')
  await player.getByRole('status', { name: '选段摘要' }).filter({ hasText: '1 处缺口' }).waitFor()
  await click(run, page.getByRole('region', { name: '最近试次' }), '导出')
  const panel = page.getByRole('dialog', { name: '导出原始数据' })
  await panel.getByLabel('文件格式').selectOption({ label: 'CSV 表组' })
  await panel.getByText(/左 10 帧.*右 20 帧/).waitFor()
  await click(run, panel, '开始导出')
  await panel.getByRole('status').filter({ hasText: '已回读核对 30 帧' }).waitFor()
  const exports = join(run.data, 'exports')
  const folder = join(exports, readdirSync(exports).find(s => s.endsWith('-CSV')))
  assert.deepEqual(readdirSync(folder).sort(), ['README.txt', 'devices.csv', 'events.csv', 'observations.csv', 'quality.csv', 'trial.csv'])
  const contents = file => readFileSync(join(folder, file + '.csv'), 'utf8')
  assert.match(contents('trial'), /T:文档样例.*T:06/)
  const rows = contents('observations').trimEnd().split('\r\n').slice(1).map(s => s.split(','))
  assert.equal(rows.length, 30)
  assert.deepEqual(rows.map(r => r[1]), Array.from({ length: 30 }, (_, n) => 'T:' + (n + 31)))
  assert(rows.every(r => !r[8] && !r[9] && r[30].startsWith('HEX:')))
  assert.equal(rows.filter(r => r[2] === 'L').length, 10)
  assert.match(contents('quality'), /T:4000000000,T:6400000000,T:5000000000,T:6400000000,,estimated/)
  assert.match(contents('quality'), /pause,.*T:5000000000,T:6000000000/)
  assert.deepEqual(readFileSync(example.part), original)
  await capture(run, page, '108-csv')
  await click(run, panel, '关闭')
  run.log('csv', { first: 31, last: 60, left: 10, right: 20, clipped: true, hardwareVerified: false })
  return restart
}

async function xlsx(run, session) {
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  const example = dualFiles(run, true, true, '07')
  const original = readFileSync(example.part)
  const restart = await launch(run)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  await page.getByRole('heading', { name: /试次 07/ }).waitFor()
  const panel = page.getByRole('dialog', { name: '导出原始数据' })
  const player = page.getByRole('region', { name: '离线回放' })
  for (const [scope, counts] of [['whole', '60 帧 · 左 20 帧 · 右 40 帧'], ['part', '27 帧 · 左 9 帧 · 右 18 帧']]) {
    if (scope === 'part') {
      await player.getByLabel('起点 (s)', { exact: true }).fill('0')
      await player.getByLabel('终点 (s)', { exact: true }).fill('4')
      await click(run, player, '应用选段')
      await player.getByRole('status', { name: '选段摘要' }).filter({ hasText: '左 9 帧' }).waitFor()
    }
    await click(run, page.getByRole('region', { name: '最近试次' }), '导出')
    await panel.getByLabel('文件格式').selectOption('xlsx')
    await panel.getByText(/1,048,575 行自动分表/).waitFor()
    if (scope === 'part') await capture(run, page, '109-xlsx')
    await click(run, panel, '开始导出')
    await panel.getByRole('status').filter({ hasText: '已回读核对 ' + counts }).waitFor()
    const file = await panel.getByText(/\.xlsx$/).innerText()
    assert.equal(join(file, '..'), join(run.data, 'exports'))
    const bytes = readFileSync(file)
    assert.equal(bytes.readUInt32LE(), 0x04034b50)
    writeFileSync(join(run.dir, '109-' + scope + '.xlsx'), bytes)
    await click(run, panel, '关闭')
  }
  assert.deepEqual(readFileSync(example.part), original)
  run.log('xlsx', { whole: [20, 40], part: [9, 18], hardwareVerified: false })
  return restart
}

async function recovery(run, session) {
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  const { DatabaseSync } = await import('node:sqlite')
  const example = dualFiles(run, true, true, '08', 'trials')
  const source = new DatabaseSync(example.part)
  const index = new DatabaseSync(example.catalog)
  try {
    const { id } = source.prepare('SELECT id FROM trial').get()
    source.exec("DELETE FROM trial_event WHERE kind='end'; UPDATE trial SET state='incomplete',ended_ms=NULL,duration_ns=NULL,active_ns=NULL")
    assert.equal(index.prepare('DELETE FROM catalog WHERE id=?').run(id).changes, 1)
  } finally {
    source.close()
    index.close()
  }
  const original = readFileSync(example.part)
  const restart = await launch(run)
  const { page } = restart
  await atWorkspace(restart, '实时监测')
  await click(run, page, '历史记录')
  const library = page.getByRole('region', { name: '历史检索' })
  const repair = page.getByRole('dialog', { name: '恢复历史记录' })
  const inspect = async () => {
    await click(run, library, '恢复记录')
    await click(run, repair, '检查默认目录')
    await repair.getByRole('status').filter({ hasText: '待恢复 1 条（未完成 1 条）' }).waitFor()
    await repair.getByText(/试次 08 · 60 帧/).waitFor()
  }
  await inspect()
  await capture(run, page, '110-recovery')
  await click(run, repair, '关闭')
  assert.equal(await library.getByText(/双脚离线复核 · 08/).count(), 0)
  await inspect()
  await click(run, repair, '确认修复索引')
  await library.getByText('已恢复 1 条索引').waitFor()
  await page.getByRole('heading', { name: /试次 08/ }).waitFor()
  await page.getByText(/已确认至第 60 帧.*结束时间均未知/).waitFor()
  assert.deepEqual(readFileSync(example.part), original)
  await shutdown(run, restart, { viaUI: true })
  const reopened = await launch(run)
  await atWorkspace(reopened, '实时监测')
  await click(run, reopened.page, '历史记录')
  await reopened.page.getByRole('heading', { name: /试次 08/ }).waitFor()
  await reopened.page.getByText(/已确认至第 60 帧/).waitFor()
  await capture(run, reopened.page, '111-recovered')
  assert.deepEqual(readFileSync(example.part), original)
  run.log('recovery', { incomplete: true, prefix: 60, bytesUnchanged: true, hardwareVerified: false })
  return reopened
}

async function delivery(run, session) {
  await shutdown(run, session, { viaUI: true })
  const { dualFiles } = await import('./fixtures/trial-review.mjs')
  const { DatabaseSync } = await import('node:sqlite')
  const { createHash } = await import('node:crypto')
  const example = dualFiles(run, false, false, '09')
  const source = new DatabaseSync(example.part)
  // Repeat the documented offline rows only in this isolated library. Keep
  // time, per-side numbering and the same-time order of each source block.
  try {
    source.exec(`BEGIN;
      WITH RECURSIVE block(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM block WHERE i<1999)
      INSERT INTO observation
      SELECT trial_id,record_no+60*i,side,side_no+(CASE side WHEN 'L' THEN 20 ELSE 40 END)*i,
        rx_ns+i*8000000000,host_unix_ms+i*8000,frame_in_chunk,device_tick,device_seq,
        p1_v,p2_v,p3_v,p4_v,p5_v,p6_v,ax_g,ay_g,az_g,gx_dps,gy_dps,gz_dps,battery_v,raw
        FROM observation CROSS JOIN block WHERE record_no<=60;
      UPDATE trial SET committed=120000,left_count=40000,right_count=80000,duration_ns=16000000000000,
        ended_ms=started_ms+16000000;
      COMMIT;`)
  } finally { source.close() }
  const digest = path => createHash('sha256').update(readFileSync(path)).digest('hex')
  const original = digest(example.part)
  const restart = await launch(run)
  const { page } = restart
  const summary = page.getByRole('region', { name: '最近试次' })
  const panel = page.getByRole('dialog', { name: '导出原始数据' })
  const player = page.getByRole('region', { name: '离线回放' })
  const history = async () => {
    await click(run, page, '历史记录')
    await summary.getByRole('heading', { name: /试次 09/ }).waitFor()
    await player.getByLabel('起点 (s)', { exact: true }).fill('0')
    await player.getByLabel('终点 (s)', { exact: true }).fill('8.000000001')
    await click(run, player, '应用选段')
    await player.getByRole('status', { name: '选段摘要' }).filter({ hasText: /左 20 帧.*右 40 帧/ }).waitFor()
  }
  const csvPart = async () => {
    await click(run, summary, '导出')
    await panel.getByLabel('文件格式').selectOption('csv')
    await click(run, panel, '开始导出')
    await panel.getByRole('status').filter({ hasText: '已回读核对 60 帧' }).waitFor()
    const folder = await panel.getByText(/-CSV$/).innerText()
    assert.equal(join(folder, '..'), join(run.data, 'exports'))
    await click(run, panel, '关闭')
    return ['trial', 'devices', 'observations', 'events', 'quality'].map(s => digest(join(folder, s + '.csv')))
  }
  await atWorkspace(restart, '实时监测')
  await history()
  const before = await csvPart()
  await click(run, summary, '本页图表')
  const chart = summary.getByRole('region', { name: '通道曲线' })
  await click(run, chart, '隐藏曲线')
  await click(run, chart, '显示曲线')
  for (const ms of [500, 160]) {
    await click(run, page, '设置')
    const view = dialog(page)
    await click(run, view, '显示与外观')
    await view.getByLabel('刷新间隔').selectOption({ label: ms + ' ms' })
    await click(run, view, '保存')
    await view.waitFor({ state: 'hidden' })
    await click(run, page, '实时监测')
    await click(run, page, '步态分析')
    await history()
  }
  const folder = join(run.data, 'exports')
  const outputs = readdirSync(folder).sort()
  await click(run, summary, '导出')
  await panel.getByLabel('文件格式').selectOption('xlsx')
  await panel.getByLabel('导出范围').selectOption({ label: '完整试次' })
  await click(run, panel, '开始导出')
  await click(run, panel, '取消导出')
  await panel.getByRole('alert').filter({ hasText: '已取消导出' }).waitFor()
  assert.deepEqual(readdirSync(folder).sort(), outputs)
  await capture(run, page, '112-delivery-cancel')
  await click(run, panel, '关闭')
  assert.deepEqual(await csvPart(), before)
  assert.equal(digest(example.part), original)
  run.log('delivery', { sourceRows: 120000, previewMs: [500, 160], selected: [20, 40], fiveTablesIdentical: true,
    cancellationClean: true, hardwareVerified: false })
  return restart
}

export const journeys = { startup, navigation, serial, receiver, sampling, binding, calibration, trial, bluetooth, settings, graphics, review, history, dual, timeline, continuity, preferences, playback, csv, xlsx, recovery, delivery }
export { capture }
