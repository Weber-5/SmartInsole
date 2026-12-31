# 串口采样频率

## Sub-features

- 频率输入 1–100 Hz 整数和「发送」按钮。
- 后端只允许单一、连续、近期有效的串口来源。先查询再写入，检查同一读取块内的冲突及设备回执。

## How to get to it (user POV)

在「设备管理 → 串口」输入频率并发送。主机只向最后连接的鞋垫转发，实机调频前只给目标鞋垫供电，重连串口。写入后断电保留。

## Driving it with Smartsole Desktop

Preconditions: 已绑定的隔离构建，无端口连接。运行 `npm.cmd --prefix verification run desktop -- run frequency`。核实默认值、非法数字、回车、无源禁用和 900 × 560 下控件位置。该用例不会发送设备指令。

## Gotchas

- 桌面空态无法证明实物采样率。Rust 测试检查拆包、双脚混入、过期凭据、拒绝、超时和错误回执。
- 确认写入时记录设备与实测频率，不能用界面刷新率替代。
