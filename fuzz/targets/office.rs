//! Office documents. The first byte picks: a file as it is, a workbook's or a document's parts (a
//! zero byte between them, put in a ZIP here, whose checksums would keep them from being changed),
//! or CSV.
#![no_main]
use ferry_logic::office::{picture_size, read_delimited, read_doc, read_sheet};

const SHEET: [&str; 6] = [
    "xl/worksheets/sheet1.xml",
    "xl/sharedStrings.xml",
    "xl/styles.xml",
    "xl/workbook.xml",
    "xl/_rels/workbook.xml.rels",
    "xl/worksheets/sheet2.xml",
];
const DOC: [&str; 5] = [
    "word/document.xml",
    "word/styles.xml",
    "word/numbering.xml",
    "word/_rels/document.xml.rels",
    "word/media/pic.png",
];

fn zipped(names: &[&str], data: &[u8]) -> Vec<u8> {
    let parts = data.splitn(names.len(), |b| *b == 0);
    ferry_logic::zip::write(names.iter().zip(parts).map(|(n, d)| (*n, d, false)))
        .expect("a small ZIP is written")
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&which, data)) = data.split_first() else {
        return;
    };
    match which % 4 {
        0 => {
            let _ = read_sheet(data.to_vec());
            let _ = read_doc(data.to_vec());
            picture_size(data);
        }
        1 => drop(read_sheet(zipped(&SHEET, data))),
        2 => drop(read_doc(zipped(&DOC, data))),
        _ => {
            read_delimited(data, "csv", "a.csv");
            read_delimited(data, "tsv", "a.tsv");
        }
    }
});
