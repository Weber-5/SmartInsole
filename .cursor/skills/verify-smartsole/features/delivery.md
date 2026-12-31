# 交付前完整性核对

## Sub-features

固定输入下对照界面读取、采集计时、按脚保存和两种导出。区分主动取消、未完成与已保存。

## How to get to it (user POV)

Preconditions: 使用已核对的 Windows x64 实际构建和隔离目录。无需接入设备。

打开历史试次并选择时间段。导出 CSV 后查看曲线，切页并改显示刷新间隔，再取消一次完整 Excel 导出，复查同一选段。实验操作见 [实机验收说明](../../../../README.md#实机验收)。

## Driving it with Smartsole Desktop

`npm.cmd --prefix verification run desktop -- run delivery` 重复说明书的离线向量到 120,000 条。比较切页、隐藏和显示曲线、改变刷新、取消前后的五张 CSV 表和源文件摘要。完整路径使用 `run all`。

`cargo test --locked --manifest-path src-tauri/Cargo.toml delivery_same_input -- --nocapture` 让相同原始输入经过解码、受控计时、真实本地写入和两种导出。可选的 `delivery_closed_observations` 只在用户授权后使用一份已结束、时间有序、无非空 WAL 的单卷双脚记录，环境变量 `SMARTSOLE_CHECK_PART` 指向该文件，显式用 `-- --ignored --nocapture`。输入只读，按原观测回放，不恢复连接代次或来源凭据。

有事件表时按原始帧序、主机时间及事件位置重放标记、暂停和继续，核对事件边界、有效时长、分脚计数和两种导出。不读取原备注。选用无断流的双脚试次，带断流或恢复的试次另按「断流与恢复」检查。旧版无事件表的记录直接核对原始观测。

## Gotchas

离线回放保留观测时间轴，并不重现无线链路或硬件采样。切页旅程与受控输入对照分开验证。运行库签名、安装包清单、程序测试、安装和真实双脚记录应分别说明证据。实机结果只由本人确认。
