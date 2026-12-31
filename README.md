# Smartsole 4.0

Windows 11 x64 智能鞋垫工作台。通过 USB 串口接收器或电脑蓝牙直连，查看双脚信号、保存试次、离线回放并导出 CSV 或 Excel。

[连接设备](#连接设备) · [归零与校准](#逐脚归零和静止校准) · [正式采集](#单脚试次) · [历史与导出](#检索和离线回放) · [构建与验收](#windows-构建) · [技术文档](技术文档.md)

## 快速开始

1. 从 [Windows 预发布版](https://github.com/Weber-5/SmartInsole/releases/tag/v4.0.0-alpha.22) 下载安装包或便携包。已安装 WebView2 时可解压便携包并启动 `smartsole.exe`。也可以使用含 WebView2 的 x64 安装包。图形异常时可用 `smartsole.exe --basic-graphics`。
2. 在「设备管理」选择串口或蓝牙。收到第一条完整、可识别的报文后，工作台自动分脚。在「实时监测」确认信号持续更新。
3. 需要基线时先进入「归零与校准」。直接记录电压和六轴数据时，在「新建试次」勾选「仅采集原始数据」。

> 本批设备的原始 `L` 对应右脚，`R` 对应左脚。软件按此规则显示，保留原标签和通道顺序。更换设备后请先分脚按压检查实际响应。自动识别不能证明实物方向或点位正确。

## 连接设备

| 方式 | 操作 |
| --- | --- |
| 主机串口 | 插入 RF-BM-2642 接收器，关闭占用端口的程序。在「串口 → 刷新端口」选择实际接收器，点「连接串口」，再给鞋垫供电。默认 512000 bit/s、8N1、无流控 |
| 蓝牙直连 | 断开占用鞋垫的接收器，打开 Windows 蓝牙。在「蓝牙 → 扫描设备」选择已辨认的设备，连接后选择实际通知特征并订阅。另一脚使用独立连接和订阅 |

查看原始字节或通知只影响预览，不会创建正式试次。每次打开串口或重新订阅都使用新的来源标识。两种传输方式不能拼成一场双脚记录。

### 采样频率

主机只向最后连接的鞋垫转发命令，回复不标足侧。**调频前请只给目标脚供电，并重新连接主机。** 收到单脚连续有效数据后输入 1–100 Hz 的整数，点「发送」。程序先查询，再按回执写入，设置断电保留。出现双侧报文、来源冲突或正在录制时禁止发送。实际接收频率与设备设定值可能不同。

### 逐脚归零和静止校准

在「设备管理 → 归零与校准」分别启动压力归零和 IMU 校准。鞋垫空载平放，每次保持静止至少 2 秒。检查结果与 `T07-<版本编号>.json`。如有移动请重试。移位后停用本脚校准，断流和重连后不沿用旧参考。压降不能直接换算为体重、力或压强。

## 单脚试次

1. 在「实时监测 → 新建试次」填写受试者代号、动作、编号和保存位置，选择已有有效信号的一脚。未校准时选「仅采集原始数据」。
2. 点「预检 → 开始采集」，看到「自动保存中」再做动作。变更表单、来源或目录后重新预检。
3. 点「结束并保存」。看到「已保存」后核对已接收和已提交帧数，用「打开位置」查看目录。提示「未完成」时保留整份记录与日志。

### 双脚试次与实时监测

两脚使用同一主机的两个独立标签，或两条独立 BLE 订阅。确认两脚均收到数据并按需校准，选「双脚」开始。等两侧首帧分别提交，再依次按压左右鞋尖，核对 P6、原始电压、曲线和提交数。两脚独立计时，不能据此认定同步。

「核对点位」默认暂用图纸。实物尺寸、方向和点位均相符后才确认，否则保留暂用图纸或选「仅显示通道」。热力图插值只供显示，不能代替原始观测或负荷标定。

### 标记与暂停

点「标记」记录当下时刻，再补备注。「暂停」时保留预览，正式计数和有效时间停止，继续后开新段。切页不会结束试次。历史时间轴可定位到标记附近的原始数据。

### 保存偏好和复测

「设置」可修改主题、曲线、单位、保存目录、分卷和导出格式，点「保存」生效。连接方式与串口参数在「设备管理」中选择。结束栏或历史中的「再采一次」沿用受试者、动作、足侧和位置，建议下一个可用编号，仍需预检。

### 断流与恢复

| 现象 | 处理 |
| --- | --- |
| 串口有字节却没有有效帧 | 查看「原始字节」，检查端口、供电、波特率和 14 字段格式 |
| 单侧约 5 秒没有有效数据 | 另一侧可继续。接回同一鞋垫，待新数据到达后按需校准，点「恢复左脚」或「恢复右脚」。不能确认同一设备时结束原记录 |
| 来源冲突 | 断开重复来源，重连原端口或重新订阅。串口冲突后的报文只供诊断，正式录制须显式恢复 |
| 写入积压或异常退出 | 核对最后提交位置，保留完整试次目录和日志。未提交的尾部无法通过重建索引找回 |

## 检索和离线回放

「历史记录」按日期、受试者、动作或编号查找。可逐条、倍速或跳转回放。选段包含起点、不含终点，暂停和缺口不补值。删除前确认整场身份和卷数，已核对分卷移到同级 `.removed-` 目录。

### CSV、Excel 与异常恢复

「导出」选择整次或当前选段，等「已回读核对」，检查分脚计数、首末记录和缺口。CSV 按目录内 `README.txt` 读取五张表，Excel 从「目录」查看分表。未完成试次只能导出已提交部分。

历史缺项时到「历史记录 → 恢复记录」选择原保存目录，核对身份和数量后再修复索引。迁移用「选择目录并复制」，不要只复制主库或删除配套日志。

默认数据根目录为 `%LOCALAPPDATA%\io.github.weber-5.smartsole`。`diagnostics/` 保存校准结果，`trials/` 保存试次，`catalog.sqlite` 是索引，`exports/` 保存导出。自选位置以软件回执为准。升级前结束任务、备份并退出。

## Windows 构建

开发机准备 [Tauri 2 Windows 依赖](https://v2.tauri.app/start/prerequisites/#windows)、稳定版 Rust MSVC、Node.js 22.12+、npm、Git 和 GitHub CLI。在仓库根目录用 PowerShell 执行。首次安装应用与验收依赖时分别运行前两行。

```powershell
npm.cmd ci
npm.cmd --prefix verification ci
npm.cmd --prefix verification run check
npm.cmd run check
npm.cmd run test:signals
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo check --locked --manifest-path src-tauri/Cargo.toml --all-targets
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm.cmd run desktop:build -- -- --locked
```

调试用 `npm.cmd run dev`。重新构建后，桌面程序输出到 `src-tauri/target/release/smartsole.exe`。首次构建会重新生成 Rust 缓存。

### Windows x64 离线交付

需要包含 WebView2 的安装包时，依次执行 `npm.cmd run windows:package` 和 `npm.cmd --prefix verification run windows:bundle`。首次打包需网络，核对用 7-Zip，可用 `SMARTSOLE_7ZIP` 指定路径。将 `artifacts/windows/<版本>/` 中的安装包与摘要一起交接。测试版应用未签名，USB 驱动需另备。安装与卸载测试仅在[隔离虚拟机](.github/workflows/windows-offline.yml)执行。

### 真实桌面验收

按[验证技能](.cursor/skills/verify-smartsole/SKILL.md)核实目标支持独立数据和 WebView2 目录后，在普通用户终端执行。以下命令针对重新构建的程序，使用已有便携版时将第一行换成实际路径。

```powershell
$env:SMARTSOLE_VERIFY_EXE = (Resolve-Path -LiteralPath .\src-tauri\target\release\smartsole.exe).ProviderPath
$env:SMARTSOLE_VERIFY_VERSION = (Get-Content -Raw package.json | ConvertFrom-Json).version
$env:SMARTSOLE_VERIFY_ISOLATED = '1'
try {
    npm.cmd --prefix verification run desktop -- run startup
} finally {
    Remove-Item -LiteralPath Env:SMARTSOLE_VERIFY_EXE,Env:SMARTSOLE_VERIFY_VERSION,Env:SMARTSOLE_VERIFY_ISOLATED
}
```

运行完整回归时把 `startup` 换成 `all`。`all` 和 `bluetooth` 会扫描真实 BLE 广播，但不主动连接。按[功能地图](.cursor/skills/verify-smartsole/features/README.md)检查 `artifacts/verification/<运行编号>/` 中的结果、截图、操作日志与退出清理状态。自动验收的临时目录会清理，实机采集请使用正常窗口。

### 实机验收

用同一匿名代号和动作完成双脚、单右、双脚复测三场。记录标记、备注、暂停与恢复，条件允许时让右脚停报并恢复。重启后离线核对三场计数、缺口、时间轴，同一选段分别导出 CSV 和 Excel 对照。反馈版本、设备条件、编号、分脚提交数、未测项与本人结论。

环境自检、桌面回归和文件回读都不能替代鞋垫实测。开发交接见 [AGENTS.md](AGENTS.md)。
