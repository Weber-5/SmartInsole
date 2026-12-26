# 实验偏好与复测

## Sub-features

外观、单位、实时曲线、连接参数、默认保存位置、自动重连、导出与分卷策略、操作帮助和原位置复测。

## How to get to it (user POV)

Preconditions: 设置与历史复测表单可离线操作。正式复测须完成所选脚当前核验。

左下角「设置」，分栏编辑后「保存」，取消不会应用。「历史记录 → 再采一次」核对受试者、动作、原位置与编号。改号或切换受试者后再次预检。

## Driving it with Smartsole Desktop

运行 `npm.cmd --prefix verification run desktop -- run preferences`、`run settings` 和 `run history`。检查截图 104–105、非法波特率、重启与恢复默认。Rust 检查默认设置向后兼容、分卷、失效位置和跨目录重名。

## Gotchas

不连接设备，不自动发调频命令。自动重连仅对明确选择的原串口意外断开尝试一次。分卷阈值在批次交界判断，实际大小可超一个事务。设置变更不回写旧记录。
