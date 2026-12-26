# 原始数据导出

## Sub-features

完整试次与选段，五张 UTF-8 表，设备与试次追溯，取消与回读校验。

## How to get to it (user POV)

Preconditions: 至少一场已提交的试次。断开设备后可操作。

在试次结束栏直接导出整次，或在历史记录选择试次和区间，点击「导出」。确认范围、格式和目录后点击「开始导出」。核对左右计数，打开导出位置。

## Driving it with Smartsole Desktop

`npm.cmd --prefix verification run desktop -- run csv` 在隔离目录读取带暂停与延迟的离线样例。从 5 秒处裁剪，核对记录 31–60、左右各 10 和 20 帧、缺口原始及裁剪边界、设备序号空值和原试次字节。

## Gotchas

编号与自由文本按说明移除首个 T:，勿启用公式。缺侧与空序号不补零。样例不代表设备时序。取消不会删除原始试次。
