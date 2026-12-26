# 写入故障与历史恢复

## Sub-features

只读检查、确认重建索引、保留损坏索引备份、核对已提交边界、校验新副本再切换目录。

## How to get to it (user POV)

Preconditions: 已结束采集，原始记录目录可用。仅在隔离测试区制造错误。

「历史记录 → 恢复记录」检查默认目录或选择包含试次文件夹的上级目录。核对编号、已提交数量和未完成项，再确认修复。为已选择的试次更换位置时，使用「选择目录并复制」，原件将保留。

## Driving it with Smartsole Desktop

`npm.cmd --prefix verification run desktop -- run recovery` 在隔离库刻意缺失一条未完成试次的索引，检查取消、修复、重启浏览及源文件一致性。Rust 另测带 WAL 的进程退出、文件身份错误、索引版本、写满回滚、重试、迁移失败和原件保留。

## Gotchas

不手动移除 WAL。物理断电、拔盘不由桌面用例模拟。未确认尾部数量和时间保持未知，不把有效前缀当作完整试次。
