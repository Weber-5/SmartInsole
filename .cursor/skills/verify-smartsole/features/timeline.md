# 试次控制与标记

## Sub-features

- 全局试次栏、暂停期间预览、标记与补备注、继续后分段、暂停中结束、关窗选择与落盘核对。
- 历史时间轴的暂停区间、接纳顺序、段号和原始帧定位。

## How to get to it (user POV)

Preconditions: 自动检查只在隔离历史库进行。实物录制随 T19 集中检查。

「实时监测 → 新建试次」，采集中切页并添加标记，暂停，继续，结束。试按窗口关闭后先选继续，再次关闭后选结束保存。保存后打开「历史记录 → 试次时间轴」，补备注、重新加载，核对原始时刻。

## Driving it with Smartsole Desktop

运行 `npm.cmd --prefix verification run desktop -- run timeline`。在真实程序中用说明书离线记录核对两段、2 秒暂停、有效 8 秒和同刻帧的定位。截图 102。另运行 Rust 试次测试及 `npm.cmd run test:signals`。

## Gotchas

- 暂停后主机接收仍更新，正式接纳和有效计时停止。两条同刻记录的次序以接纳序号为准。
- 时间轴样例不能证明真实操作延迟或代替 T19。单纯关闭窗口不应静默结束录制。
