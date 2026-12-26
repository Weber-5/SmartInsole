//! Only the small directory sheet stays in memory. Other worksheets stream
//! directly to the temporary ZIP, including observations with unique raw bytes.
use super::*;
use calamine::{DataRef, Reader, Xlsx, open_workbook};
use rust_xlsxwriter::{Format, Workbook, Worksheet};
use std::io::BufWriter;

const LIMIT: u32 = 1_048_575;
const INDEX: &[&str] = &[
    "工作表",
    "内容",
    "数据行数",
    "首条记录号",
    "末条记录号",
    "左脚帧数",
    "右脚帧数",
    "说明",
];

fn title(table: Table) -> &'static str {
    match table {
        Table::Trial => "试次",
        Table::Devices => "设备",
        Table::Observations => "原始观测",
        Table::Events => "事件",
        Table::Quality => "质量",
    }
}

fn description(table: Table) -> &'static str {
    match table {
        Table::Trial => "时间为主机时间，选段含起点、不含终点。trial_id 对应原试次目录。",
        Table::Devices => "按足侧和接纳序号查找设备代次、原文标签、布局与校准参考。",
        Table::Observations => {
            "电压 V，加速度 g，角速度 °/s。纳秒与序号以文本保存，HEX: 后为原始字节。"
        }
        Table::Events => "标记、暂停、继续与连接变化。接纳顺序见 accept_no。",
        Table::Quality => "缺口与选段交集。空值表示未知或不适用，0 是已知数值。",
    }
}

// Hash position and type, not formatting. A numeric zero, text "0", or
// an absent cell at the same address must never compare equal.
#[derive(Default)]
struct Audit {
    hash: Sha256,
    rows: u32,
}

impl Audit {
    fn add(&mut self, row: u32, col: u32, kind: u8, bytes: &[u8]) {
        self.rows = self.rows.max(row);
        self.hash.update(row.to_le_bytes());
        self.hash.update(col.to_le_bytes());
        self.hash.update([kind]);
        self.hash.update((bytes.len() as u64).to_le_bytes());
        self.hash.update(bytes);
    }
    fn string(&mut self, row: u32, col: u32, s: &str) {
        self.add(row, col, b's', s.as_bytes());
    }
    fn numeric(&mut self, row: u32, col: u32, n: f64) {
        self.add(
            row,
            col,
            b'n',
            &if n == 0.0 { 0f64 } else { n }.to_le_bytes(),
        );
    }
}

struct Sheet {
    table: Table,
    name: String,
    audit: Audit,
    first: Option<String>,
    last: Option<String>,
    feet: [u32; 2],
}

fn head(sheet: &mut Worksheet, name: &str, columns: &[&str]) -> Result<Audit> {
    sheet.set_name(name).map_err(|_| WRITE)?;
    sheet.set_freeze_panes(1, 1).map_err(|_| WRITE)?;
    sheet
        .set_column_range_width(0, columns.len() as u16 - 1, 19)
        .map_err(|_| WRITE)?;
    sheet.set_column_width(0, 40).map_err(|_| WRITE)?;
    if columns == INDEX {
        sheet.set_column_width(7, 86).map_err(|_| WRITE)?;
    }
    let format = Format::new()
        .set_bold()
        .set_font_color(0xffffff)
        .set_background_color(0x1d4575);
    let mut audit = Audit::default();
    for (col, header) in columns.iter().enumerate() {
        sheet
            .write_string_with_format(0, col as u16, *header, &format)
            .map_err(|_| WRITE)?;
        audit.string(0, col as u32, header);
    }
    Ok(audit)
}

fn write(sheet: &mut Worksheet, audit: &mut Audit, cells: &[Cell]) -> Result<()> {
    let row = audit.rows + 1;
    for (i, cell) in cells.iter().enumerate() {
        let col = i as u16;
        match cell {
            Cell::Blank => {}
            Cell::Text(s) | Cell::Label(s) if !s.is_empty() => {
                sheet
                    .write_string(row, col, s.as_str())
                    .map_err(|_| WRITE)?;
                audit.string(row, i as u32, s);
            }
            Cell::Text(_) | Cell::Label(_) => {}
            Cell::Number(s) => {
                let v = s.parse::<f64>().map_err(|_| READ)?;
                sheet.write_number(row, col, v).map_err(|_| WRITE)?;
                audit.numeric(row, i as u32, v);
            }
        }
    }
    Ok(())
}

struct Book {
    workbook: Workbook,
    sheets: Vec<Sheet>,
    index: Audit,
}

impl Book {
    fn new(file: fs::File) -> Result<Self> {
        let mut workbook = Workbook::new();
        workbook
            .use_zip_large_file(true)
            .set_zip_compression_level(1);
        let index = head(workbook.add_worksheet(), "目录", INDEX)?;
        workbook
            .save_to_writer_start(BufWriter::new(file))
            .map_err(|_| WRITE)?;
        Ok(Self {
            workbook,
            sheets: Vec::new(),
            index,
        })
    }

    fn finish(mut self, path: &Path, job: &Job) -> Result<()> {
        job.check()?;
        let sheet = self.workbook.worksheet_from_index(0).map_err(|_| WRITE)?;
        for entry in &self.sheets {
            let count = |i: usize| {
                if entry.table == Table::Observations {
                    number(entry.feet[i])
                } else {
                    Cell::Blank
                }
            };
            write(
                sheet,
                &mut self.index,
                &[
                    label(&entry.name),
                    label(title(entry.table)),
                    number(entry.audit.rows),
                    entry.first.as_ref().map_or(Cell::Blank, text),
                    entry.last.as_ref().map_or(Cell::Blank, text),
                    count(0),
                    count(1),
                    label(description(entry.table)),
                ],
            )?;
        }
        self.workbook.save_to_writer_finish().map_err(|_| WRITE)?;
        drop(self.workbook);
        job.readback.store(true, Ordering::Relaxed);
        let mut book: Xlsx<_> = open_workbook(path).map_err(|_| MISMATCH)?;
        let names = book.sheet_names();
        if names.len() != self.sheets.len() + 1 {
            return Err(MISMATCH);
        }
        let expected = std::iter::once(("目录".to_owned(), self.index))
            .chain(self.sheets.into_iter().map(|s| (s.name, s.audit)));
        for (name, (title, expected)) in names.iter().zip(expected) {
            job.check()?;
            if *name != title {
                return Err(MISMATCH);
            }
            let mut cells = book.worksheet_cells_reader(name).map_err(|_| MISMATCH)?;
            let mut actual = Audit::default();
            while let Some(cell) = cells.next_cell().map_err(|_| MISMATCH)? {
                let (r, c) = cell.get_position();
                if c == 0 {
                    job.check()?;
                }
                match cell.get_value() {
                    DataRef::Empty => {}
                    DataRef::SharedString(s) => actual.string(r, c, s),
                    DataRef::String(s) => actual.string(r, c, s),
                    DataRef::Int(n) => actual.numeric(r, c, *n as f64),
                    DataRef::Float(n) => actual.numeric(r, c, *n),
                    _ => return Err(MISMATCH),
                }
            }
            if expected.rows != actual.rows || expected.hash.finalize() != actual.hash.finalize() {
                return Err(MISMATCH);
            }
        }
        Ok(())
    }
}

impl Target for Book {
    fn begin(&mut self, table: Table) -> Result<()> {
        let n = 1 + self.sheets.iter().filter(|e| e.table == table).count();
        let name = if n == 1 && table != Table::Observations {
            title(table).to_owned()
        } else {
            format!("{}_{n:03}", title(table))
        };
        let sheet = self
            .workbook
            .add_worksheet_with_streaming()
            .map_err(|_| WRITE)?;
        let audit = head(sheet, &name, table.header())?;
        self.sheets.push(Sheet {
            table,
            name,
            audit,
            first: None,
            last: None,
            feet: [0; 2],
        });
        Ok(())
    }

    fn row(&mut self, cells: &[Cell]) -> Result<()> {
        let current = self.sheets.last().ok_or(WRITE)?;
        if cells.len() != current.table.header().len() {
            return Err(MISMATCH);
        }
        if current.audit.rows == LIMIT {
            self.begin(current.table)?;
        }
        let sheet = self.sheets.last_mut().ok_or(WRITE)?;
        if sheet.table == Table::Observations {
            let (Cell::Text(n), Cell::Label(side)) = (&cells[1], &cells[2]) else {
                return Err(READ);
            };
            sheet.first.get_or_insert_with(|| n.clone());
            sheet.last = Some(n.clone());
            sheet.feet[usize::from(side == "R")] += 1;
        }
        let page = self.workbook.worksheets_mut().last_mut().ok_or(WRITE)?;
        write(page, &mut sheet.audit, cells)
    }
}

pub(super) fn publish(
    plan: &Snapshot<'_>,
    job: &Job,
    dir: &Path,
    dest: PathBuf,
) -> Result<PathBuf> {
    if dest.exists() {
        return Err(COLLISION);
    }
    let file = tempfile::NamedTempFile::new_in(dir).map_err(|_| WRITE)?;
    let mut book = Book::new(file.reopen().map_err(|_| WRITE)?)?;
    plan.write(&mut book, job)?;
    book.finish(file.path(), job)?;
    file.as_file().sync_all().map_err(|_| WRITE)?;
    job.check()?;
    file.persist_noclobber(&dest).map_err(|_| WRITE)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_or_overlong_cell_does_not_complete_workbook() {
        for cancel in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            {
                let tmp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
                let mut book = Book::new(tmp.reopen().unwrap()).unwrap();
                book.begin(Table::Events).unwrap();
                let mut cells: Vec<_> = Table::Events.header().iter().map(text).collect();
                book.row(&cells).unwrap();
                if cancel {
                    let job = Job::new(Uuid::new_v4());
                    job.cancel();
                    assert_eq!(book.finish(tmp.path(), &job), Err(CANCEL));
                } else {
                    cells[10] = text("测试".repeat(16_384));
                    assert_eq!(book.row(&cells), Err(WRITE));
                }
            }
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    #[ignore = "Run explicitly in release mode. Writes and reads back three full-size workbooks."]
    fn excel_actual_sheet_limits() {
        for n in [LIMIT - 1, LIMIT, LIMIT + 1] {
            let started = std::time::Instant::now();
            let file = tempfile::NamedTempFile::new().unwrap();
            let mut book = Book::new(file.reopen().unwrap()).unwrap();
            book.begin(Table::Observations).unwrap();
            let mut cells: Vec<_> = Table::Observations
                .header()
                .iter()
                .map(|_| Cell::Blank)
                .collect();
            cells[0] = text("0012");
            cells[20] = number(3.271195);
            cells[21] = number(0);
            cells[22] = number(-0.123456);
            for i in 1..=n {
                cells[1] = text(i);
                cells[2] = label(if i % 3 == 0 { "R" } else { "L" });
                cells[6] = text(10_000_000_000_000_000u64 + u64::from(i));
                book.row(&cells).unwrap();
            }
            assert_eq!(book.sheets.len(), 1 + usize::from(n > LIMIT));
            let first = &book.sheets[0];
            let hi = n.min(LIMIT);
            assert_eq!(first.audit.rows, hi);
            assert_eq!(first.last, Some(hi.to_string()));
            assert_eq!(first.feet, [hi - hi / 3, hi / 3]);
            if n > LIMIT {
                let tail = &book.sheets[1];
                assert_eq!(tail.name, "原始观测_002");
                assert_eq!(tail.audit.rows, 1);
                assert_eq!(tail.first, Some(n.to_string()));
                assert_eq!(tail.last, tail.first);
            }
            book.finish(file.path(), &Job::new(Uuid::new_v4())).unwrap();
            eprintln!(
                "Verified {n} observation rows, {} bytes in {:?}",
                file.as_file().metadata().unwrap().len(),
                started.elapsed()
            );
        }
    }
}
