# Smartsole 测试地图

## 当前状态

先在仓库根目录执行 `npm.cmd --prefix verification ci`、`npm.cmd --prefix verification run check` 和 `npm.cmd --prefix verification run gate`。自检证明工具和阻塞规则可用，不能代替应用或实机测试。

## Windows 桌面用例

按 [Launch](../SKILL.md#launch) 绑定内嵌本地资源的独立实例后执行。未绑定时必须返回 WAITING_FOR_APP。

| 功能 | 需要实现的用户路径 | 绑定后的命令 |
| --- | --- | --- |
| [startup](startup.md) | 空目录、无设备、重载与退出 | `npm.cmd --prefix verification run desktop -- run startup` |
| [navigation](navigation.md) | 五个工作区、设备管理两个入口、键盘 | `npm.cmd --prefix verification run desktop -- run navigation` |
| [serial](serial.md) | Windows 实际端口、刷新、参数与恢复预设 | `npm.cmd --prefix verification run desktop -- run serial` |
| [receiver](receiver.md) | 离线原文核对、足侧与单位、错误行恢复，不连接硬件 | `npm.cmd --prefix verification run desktop -- run receiver` |
| [sampling](sampling.md) | 串口留样方式、实物标记指引、元数据限制、无源禁用 | `npm.cmd --prefix verification run desktop -- run sampling` |
| [binding](binding.md) | 串口与蓝牙足侧核验、六路状态、离线数据隔离与无源禁用 | `npm.cmd --prefix verification run desktop -- run binding` |
| [calibration](calibration.md) | 两种连接下逐脚独立归零与静止校准、无源禁用 | `npm.cmd --prefix verification run desktop -- run calibration` |
| [trial](trial.md) | 单脚试次表单、编号与原始量选择、无设备预检、取消和历史空态 | `npm.cmd --prefix verification run desktop -- run trial` |
| [history](history.md) | 隔离目录离线样例、重启后分页与原文、复测重名和只读核对 | `npm.cmd --prefix verification run desktop -- run history` |
| [dual](dual.md) | 双脚预检、点位核对、分脚原文、热力图与通道曲线的只读历史检查 | `npm.cmd --prefix verification run desktop -- run dual` |
| [bluetooth](bluetooth.md) | 真实 BLE 扫描、取消、重载与扫描中退出，不自动连接 | `npm.cmd --prefix verification run desktop -- run bluetooth` |
| [review](review.md) | 本地蓝牙留样、原始电压和六轴、来源与坏行恢复，无需设备 | `npm.cmd --prefix verification run desktop -- run review` |
| [settings](settings.md) | 外观设置、取消、保存及重启回读 | `npm.cmd --prefix verification run desktop -- run settings` |
| [graphics](graphics.md) | 基础图形、中文路径、独立配置及离线重载 | `npm.cmd --prefix verification run desktop -- run graphics` |
| [timeline](timeline.md) | 标记备注、暂停时长、跨段定位及重载 | `npm.cmd --prefix verification run desktop -- run timeline` |
| [continuity](continuity.md) | 单侧缺口、暂停重叠、分脚有效时长与未知丢包 | `npm.cmd --prefix verification run desktop -- run continuity` |
| [preferences](preferences.md) | 实验参数、输入校验、分卷偏好、取消与重启保持 | `npm.cmd --prefix verification run desktop -- run preferences` |
| [playback](playback.md) | 历史查询、倍速与逐条回放、相邻选段和删除保护 | `npm.cmd --prefix verification run desktop -- run playback` |
| [csv](csv.md) | 导出原始 CSV 表组，回读选段和跨界缺口 | `npm.cmd --prefix verification run desktop -- run csv` |
| [xlsx](xlsx.md) | Excel 工作簿、长表索引与精度 | `npm.cmd --prefix verification run desktop -- run xlsx` |
| [recovery](recovery.md) | 恢复历史索引、核对未完成记录与副本 | `npm.cmd --prefix verification run desktop -- run recovery` |
| [delivery](delivery.md) | 离线交付、切页与取消长记录导出 | `npm.cmd --prefix verification run desktop -- run delivery` |

## 维护和取证

每个入口分别记录动作和结果。后续开发按真实控件、实际结构和版本校对脚本，补齐本次新增功能。尚未实现的入口列为待验证，不能提前报通过。证据按运行编号保存在 `artifacts/verification/`。首次真实启动须核对隔离、进程、版本、目录、原生返回的实例标识和证据留存。
