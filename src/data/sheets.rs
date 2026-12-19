//! Spreadsheets (xlsx, xlsb, xls, ods), read with calamine. Cells show their
//! values: what a formula last calculated, dates as ISO 8601.

use super::{Book, Builder, Kind, Listing, Parts, Table};
use crate::archive::{Cancelable, Contents, Origin};
use calamine::{Data, Reader, SheetType, SheetVisible, Sheets};
use std::io;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub fn load(origin: &Origin, book: Book, cancel: &AtomicBool) -> io::Result<Contents> {
    let reader = Cancelable {
        inner: origin.reader()?,
        cancel,
    };
    let err = |e: &dyn std::fmt::Display| {
        super::invalid(format!("not a readable {} workbook: {e}", book.label()))
    };
    let mut wb = match book {
        Book::Xlsx => Sheets::Xlsx(calamine::open_workbook_from_rs(reader).map_err(|e| err(&e))?),
        Book::Xlsb => Sheets::Xlsb(calamine::open_workbook_from_rs(reader).map_err(|e| err(&e))?),
        Book::Xls => Sheets::Xls(calamine::open_workbook_from_rs(reader).map_err(|e| err(&e))?),
        Book::Ods => Sheets::Ods(calamine::open_workbook_from_rs(reader).map_err(|e| err(&e))?),
    };
    let meta: Vec<_> = wb.sheets_metadata().to_vec();
    let mut tables = Vec::new();
    // Rows as in the table: under its header row.
    let mut listing = Listing::new(String::new(), "Rows\tColumns\tName");
    let mut others = 0;
    for sheet in &meta {
        if matches!(sheet.typ, SheetType::ChartSheet | SheetType::Vba) {
            others += 1;
            continue;
        }
        let (rows, cols, table) = match wb.worksheet_range(&sheet.name) {
            Ok(range) => {
                let t = table(&range, &format!("{} sheet “{}”", book.label(), sheet.name));
                (t.rows.to_string(), t.cols.to_string(), Ok(Arc::new(t)))
            }
            Err(e) => ("?".into(), "?".into(), Err(format!("{}: {e}", sheet.name))),
        };
        let shown = match sheet.visible {
            SheetVisible::Visible => sheet.name.clone(),
            _ => format!("{} (hidden)", sheet.name),
        };
        listing.row(&[&rows, &cols], &shown);
        tables.push(table);
    }
    if tables.len() == 1 {
        let t = tables.pop().unwrap().map_err(super::invalid)?;
        return Ok(Contents::Table(t));
    }
    let mut summary = format!(
        "{} workbook: {}",
        book.label(),
        super::plural(tables.len(), "sheet", "sheets")
    );
    if others > 0 {
        summary += &format!(
            " ({} not shown)",
            super::plural(others, "chart or macro sheet", "chart or macro sheets")
        );
    }
    listing.summary = summary;
    Ok(listing.finish(Kind::Book(book), origin, Parts::Sheets(tables)))
}

/// A sheet's cells, from its first used row and column.
fn table(range: &calamine::Range<Data>, what: &str) -> Table {
    let mut rows = range.rows();
    let mut what = what.to_string();
    if let Some((r, c)) = range.start().filter(|&s| s != (0, 0)) {
        what += &format!(", from cell {}{}", column_name(c), r + 1);
    }
    let Some(first) = rows.next() else {
        return Builder::new(Vec::<String>::new())
            .finish("spreadsheet", &format!("{what} (empty)"));
    };
    let mut b = Builder::new(first.iter().map(cell));
    for row in rows {
        if !b.row(row.iter().map(cell)) {
            break;
        }
    }
    b.finish("spreadsheet", &what)
}

/// A spreadsheet column's letters: 0 is A, 26 is AA.
fn column_name(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

fn cell(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => super::number(*f),
        Data::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).into(),
        Data::Error(e) => e.to_string(),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::DateTime(dt) => {
            if dt.is_duration() {
                let secs = (dt.as_f64() * 86400.0).round() as i64;
                let sign = if secs < 0 { "-" } else { "" };
                let s = secs.abs();
                format!("{sign}{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
            } else {
                match dt.as_datetime() {
                    // A time of day alone is stored as a fraction of a day.
                    Some(t) if (0.0..1.0).contains(&dt.as_f64()) => {
                        t.format("%H:%M:%S").to_string()
                    }
                    Some(t) if t.time() == chrono::NaiveTime::MIN => {
                        t.format("%Y-%m-%d").to_string()
                    }
                    Some(t) => t.format("%Y-%m-%d %H:%M:%S").to_string(),
                    None => super::number(dt.as_f64()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_names() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(701), "ZZ");
        assert_eq!(column_name(702), "AAA");
    }
}
