# Excel 长表导出

## Sub-features

同一试次的整场与选段，文本精度、数值类型、目录与自动换表。分表索引记录每段首末号和左右计数。

## How to get to it (user POV)

Preconditions: 有一条可复查的试次，无需连接设备。

从结束栏或「历史记录」点击「导出」，格式选「Excel 工作簿」，确认范围和目标。回读完成后打开导出位置，检查目录和各表。

## Driving it with Smartsole Desktop

`npm.cmd --prefix verification run desktop -- run xlsx` 在真实程序中将隔离样例分别导出整场和前 4 秒，核对左右计数和原文件未变。证据目录中保留两份样例工作簿。另用 `cargo test --release --locked --manifest-path src-tauri/Cargo.toml excel_actual_sheet_limits -- --ignored --nocapture` 写入和流式回读满表前、满表、满表后一条。

## Gotchas

原始观测表第一行为表头。编号、纳秒和长序号按文本存储。对照 CSV 时先去掉单个文本前缀。显示的小数位数由阅读器控制，原始字节可用 raw_hex 核对。
