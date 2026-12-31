---
name: verify-smartsole
description: 检查 Smartsole 的测试环境、任务计划状态和人工实测边界。在真实 Windows Tauri 桌面构建可用后，用 Playwright 驱动独立 WebView2，留存截图、操作日志与回读证据。
---

# Smartsole 项目级验证技能

从 SmartInsole 仓库根目录运行。先读 [工作约定](../../../AGENTS.md) 和[测试地图](features/README.md)。本技能只负责验证，不构建、生成或修补应用。

**当前基线**　使用开发者已构建的 Windows 桌面目标。不得把环境通过、模拟输入、旧版程序或早期实验截图算作新应用通过。

## Launch

1. Windows x64，Node.js 22.12+、npm、Git、GitHub CLI 和 WebView2。依赖仅安装到测试目录。在仓库根目录执行 `npm.cmd --prefix verification ci`。新机器需能访问 npm 或已具备缓存。
2. 执行 `npm.cmd --prefix verification run check`。要求退出码 0，报告中 `scope` 为 `verification-environment`，`appVerified` 和 `hardwareVerified` 均为 false。这一步不访问蓝牙、不启动应用、不写 GitHub。
3. `npm.cmd --prefix verification run gate` 只读查询 GitHub。原计划已撤销。`NO_PLAN` 表示没有可领取的任务，不作为实测证据。新的票务计划按 [工作约定](../../../AGENTS.md) 核实。
4. 仅在开发者交付真实桌面目标后绑定。先核实该版本支持 `SMARTSOLE_DATA_DIR` 独立目录、`SMARTSOLE_VERIFY_HIDDEN` 后台运行、独立 WebView2 用户配置和无设备启动。只有证据确凿时才设置隔离确认。以下命令用交互输入选择仓库内已经构建的程序，不自动搜索或编译。

   ```powershell
   $env:SMARTSOLE_VERIFY_EXE = (Resolve-Path -LiteralPath (Read-Host '实际桌面 exe 的路径')).ProviderPath
   $env:SMARTSOLE_VERIFY_VERSION = Read-Host '该构建实际版本'
   $env:SMARTSOLE_VERIFY_ISOLATED = '1'
   npm.cmd --prefix verification run desktop -- run startup
   ```

   若应用还没有独立数据目录，不设置上述变量，不启动测试。目标路径或文件缺失时，命令以 2 和 `WAITING_FOR_APP` 结束。其他前提不满足也不得记为成功。完成验收后释放上述三个会话环境变量。
5. 目标应从空目录直接进入可用的工作区，无需数据库种子或登录。入口为内嵌应用的本地来源。按 [构建与验收](../../../README.md) 选择已生成的程序，核对 [驱动](../../../verification/desktop.mjs) 和 [用例](../../../verification/journeys.mjs)。每个功能测试只覆盖其已具备的前提。

## Doctor

- `npm.cmd --prefix verification run doctor` 为只读环境诊断，展示工具、可选开发链和目标状态。`ENV_READY` 表示工具可用。`TARGET_SELECTED` 只代表通过了目标路径和版本预检。
- 桌面验收每次启动都检查实际进程、二进制摘要、监听地址、端口与 WebView2 父子关系、临时目录所有权、应用版本、原生实例和可见导航。禁止操作未通过身份检查的窗口。
- 要单独复核时先在终端 A 执行 `npm.cmd --prefix verification run desktop -- inspect`。若已绑定且启动成功，按 A 打印的完整 doctor 命令在仓库根目录的终端 B 执行，两个终端使用相同的已验证目标及环境变量。60 秒后 A 会关窗。旧实例再次检查必须失败。未建立应用目标时 inspect 也必须停止。

## Drive

- 查看 [桌面验收路径](features/README.md)。目标就绪后按实际支持范围逐项运行。完整桌面命令为 `npm.cmd --prefix verification run desktop -- run all`。未实现的路径记录为待验证，不得删掉断言或用另一入口的结果代替。
- 使用应用真实的控件名称、键盘和操作路径，优先选角色和可访问名称。不得直接改 Vue 状态、调用内部写命令或注入假读数代替用户操作。未来实现变化时校准测试选择器，保留验收语义。
- `all` 和 `bluetooth` 需要已开启的 Windows BLE 适配器，将实际扫描但不选择或连接设备。单独运行其他路径不会触发扫描。隔离目录退出即清理，用户实测必须另用正常桌面实例。自动回归不包含鞋垫实测。实机部分按 [工作约定](../../../AGENTS.md) 交接。

## Evidence

测试证据按运行编号放在 `artifacts/verification/`，与临时数据分开。按输出的 Evidence 路径找本次报告。

- 环境检查生成 `environment.json`、`checks.txt` 和 `result.json`。对照退出码、缺失工具和被测对象状态。GitHub 实时状态另以只读命令报告。
- 真实目标接入后，桌面验收生成 `build.json`、`doctor-*.json`、`events.jsonl`、同名 PNG 与 ARIA，以及 `result.json`。设置用例还要有磁盘回读和第二个进程的证据。检查 `mode=run`、目标功能列表、通过状态、进程退出和清理结果。inspect 只证明连接健康。
- 记录实际命令、操作、可观察结果、未测项和失败原因。公开 Issue 只留脱敏摘要，不上传原始日志、设备地址、受试者信息、视频和个人机器路径。

## Cleanup

- 环境自检与 GitHub 检查没有常驻实例。未绑定程序时不创建桌面进程或临时用户配置。
- 有目标时，每次使用独立的本机回环端口与临时用户目录。优先经应用退出入口关闭，确认进程退出与端口释放。失败时只处理本次所持有的进程句柄，严禁按进程名批量停止。
- 临时目录必须同时匹配编号、真实路径和所有权凭据。未知链接、占用或归属不明时停止并报告。任何清理均保留证据，完成后重新打开报告和至少一项对应证据。
- 故障复核时不要连接他人的应用，不要删除正常数据或重用生产配置。不得以离线自动化替代人工验收。

## Helpers

- `npm.cmd --prefix verification test` 只跑测试用例。完整环境检查用 `npm.cmd --prefix verification run check`。
- `npm.cmd --prefix verification run windows:bundle` 检查已构建的 NSIS 包、WebView2 签名和包内程序，输出版本化交接目录，不执行安装。部署验收见 [Windows x64 离线交付](../../../README.md#windows-x64-离线交付)。基础图形使用独立的 `webview-basic` 配置目录。
- `npm.cmd --prefix verification run gate` 只读核对 GitHub 任务计划。测试连接方式见 [Playwright 的 WebView2 指南](https://playwright.dev/docs/webview2)。
- 桌面工具由 `npm.cmd --prefix verification run desktop -- run all` 统一调用，包含进程核验、驱动、用例和清理，不能直接跳过进程核验。新功能落地后维护功能地图及真实可验证断言。可用 `/maintain-verification-skill` 复查地图（若已安装）。
