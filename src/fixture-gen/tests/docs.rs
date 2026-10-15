//! Documents that say the same thing in different files: PDFs (plain and compressed), Word files, plain text; the exact copy of one
//! of them; documents that must NOT match (different text, too short, scanned/no text, unsupported old format).

use dupelens_core::kinds::{self, Category};
use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, DocSimilarityConfig, ScanConfig, ScanOutcome, SimilarBasis};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

/// `n` words of pseudo text from a vocabulary seeded by `seed`, as sentences of ten words.
fn sentences(seed: u64, n: usize) -> Vec<String> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let words: Vec<String> = (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            format!("term{}", x % 3000)
        })
        .collect();
    words.chunks(10).map(|c| c.join(" ") + ".").collect()
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)")
}

/// A small valid PDF with the text as lines of a Helvetica page. `variant` changes the byte layout (object order, producer,
/// font size, compression) without changing the words.
fn pdf(lines: &[String], variant: u8) -> Vec<u8> {
    let size = 10 + variant as usize;
    let mut content = format!("BT /F1 {size} Tf 40 780 Td {} TL\n", size + 3);
    for l in lines {
        content.push_str(&format!("({}) Tj T*\n", esc(l)));
    }
    content.push_str("ET\n");
    pdf_with_content(content, variant)
}

/// A PDF page with the given content stream (text drawing commands, or just graphics for a "scanned" page).
fn pdf_with_content(content: String, variant: u8) -> Vec<u8> {
    let (stream, filter): (Vec<u8>, &str) = if variant % 2 == 1 {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(content.as_bytes()).unwrap();
        (e.finish().unwrap(), " /Filter /FlateDecode")
    } else {
        (content.into_bytes(), "")
    };
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        {
            let mut o = format!("<< /Length {}{filter} >>\nstream\n", stream.len()).into_bytes();
            o.extend_from_slice(&stream);
            o.extend_from_slice(b"\nendstream");
            o
        },
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
        format!("<< /Producer (maker {variant}) /CreationDate (D:2026010{variant}000000) >>").into_bytes(),
    ];
    if variant >= 2 {
        objs.push(vec![b' '; variant as usize * 7]); // padding object: another byte layout
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

fn docx(lines: &[String]) -> Vec<u8> {
    let mut body = String::new();
    for l in lines {
        // text split into runs the way Word does it
        let mid = l.len() / 2;
        let cut = (mid..l.len()).find(|&i| l.is_char_boundary(i)).unwrap_or(l.len());
        body.push_str(&format!("<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>", &l[..cut], &l[cut..]));
    }
    let xml = format!("<?xml version=\"1.0\"?><w:document><w:body>{body}</w:body></w:document>");
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        w.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(xml.as_bytes()).unwrap();
        w.finish().unwrap();
    }
    buf.into_inner()
}

fn put(root: &Path, rel: &str, data: &[u8]) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

struct World {
    _td: tempfile::TempDir,
    root: std::path::PathBuf,
}

fn world() -> World {
    let td = tempfile::tempdir().unwrap();
    let r = td.path().join("docs");
    let a = sentences(1, 300);
    let mut a_edit = a.clone();
    a_edit[3] = "A completely rewritten sentence about something else entirely.".into();
    a_edit[17] = "Another sentence that was added during the review of the contract.".into();
    a_edit.push("Signed in two copies.".into());
    let b = sentences(2, 250);
    put(&r, "contract.pdf", &pdf(&a, 0));
    put(&r, "Mail/contract copy.pdf", &pdf(&a, 0)); // exact copy (byte for byte)
    put(&r, "contract (re-saved).pdf", &pdf(&a, 1));
    put(&r, "contract padded.pdf", &pdf(&a, 2));
    put(&r, "contract_v2.docx", &docx(&a_edit));
    put(&r, "contract final.docx", &docx(&a));
    put(&r, "contract.txt", a.join("\n").as_bytes());
    put(&r, "report.pdf", &pdf(&b, 0));
    put(&r, "report.docx", &docx(&b));
    put(&r, "memo.pdf", &pdf(&sentences(3, 280), 0)); // different text
    put(&r, "short.txt", b"Remember to call back tomorrow about the invoice.");
    put(&r, "old.doc", &[0xD0, 0xCF, 0x11, 0xE0, 1, 2, 3, 4, 5, 6, 7, 8]); // legacy binary format
    // a "scanned" PDF: only a drawn rectangle, no text layer
    put(&r, "scanned.pdf", &pdf_with_content("0.5 g 40 40 400 600 re f\n".to_string(), 0));
    World { _td: td, root: r }
}

fn cfg(root: &Path, percent: u8) -> ScanConfig {
    ScanConfig {
        roots: vec![root.to_path_buf()],
        excluded: vec![],
        extensions: kinds::extensions_for(&[Category::Document]),
        doc_similarity: Some(DocSimilarityConfig { min_percent: percent }),
        io_threads: 2,
        cpu_threads: 3,
        ..Default::default()
    }
}

fn names(out: &ScanOutcome) -> BTreeSet<BTreeSet<String>> {
    out.similar_groups.iter().map(|g| g.files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string()).collect()).collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn versions_of_a_document_are_grouped_across_formats() {
    let w = world();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&w.root, 75), &CancelToken::new(), None).unwrap();
    let got = names(&out);
    // contract.pdf stands for its byte-identical copy (that pair is on the exact page)
    let want: BTreeSet<BTreeSet<String>> = [
        set(&["contract.pdf", "contract (re-saved).pdf", "contract padded.pdf", "contract_v2.docx", "contract final.docx", "contract.txt"]),
        set(&["report.pdf", "report.docx"]),
    ]
    .into_iter()
    .collect();
    assert_eq!(got, want, "{:#?}", out.similar_groups.iter().map(|g| (g.text_percent, g.files.iter().map(|f| f.path.display().to_string()).collect::<Vec<_>>())).collect::<Vec<_>>());
    assert!(out.similar_groups.iter().all(|g| g.basis == SimilarBasis::Text && g.text_percent.is_some()));
    let contract = out.similar_groups.iter().find(|g| g.files.len() == 6).unwrap();
    assert!(contract.text_percent.unwrap() >= 75 && contract.text_percent.unwrap() < 100, "{:?}", contract.text_percent);
    let report = out.similar_groups.iter().find(|g| g.files.len() == 2).unwrap();
    assert_eq!(report.text_percent, Some(100), "the same words in a PDF and a Word file");
    // the byte-identical copy is an exact group of its own
    assert_eq!(out.exact_groups.len(), 1);
    assert_eq!(out.exact_groups[0].files.len(), 2);
    // what could not be matched is counted, never grouped
    assert_eq!(out.stats.docs_unsupported, 1, "old.doc");
    assert!(out.stats.docs_short >= 2, "short.txt and the scanned PDF have too little text: {:?}", out.stats);
    assert_eq!(out.stats.docs_failed, 0, "{:?} {:?}", out.stats, out.issues);
}

#[test]
fn a_stricter_setting_keeps_only_close_versions() {
    let w = world();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&w.root, 97), &CancelToken::new(), None).unwrap();
    let got = names(&out);
    // the edited Word version (three changed sentences) drops out; identical wording stays together
    assert!(got.iter().any(|g| g.contains("contract.pdf") && g.contains("contract.txt") && g.contains("contract final.docx") && !g.contains("contract_v2.docx")), "{got:?}");
    assert!(got.contains(&set(&["report.pdf", "report.docx"])));
}

#[test]
fn rescans_read_only_what_changed() {
    let w = world();
    let store = Store::open_in_memory().unwrap();
    let first = run_scan(&store, &cfg(&w.root, 75), &CancelToken::new(), None).unwrap();
    assert!(first.stats.docs_read >= 9, "{:?}", first.stats);
    let again = run_scan(&store, &cfg(&w.root, 75), &CancelToken::new(), None).unwrap();
    assert_eq!((again.stats.docs_read, again.stats.docs_short, again.stats.docs_unsupported), (0, 0, 0), "nothing is read again");
    assert_eq!(names(&again), names(&first));
    // an edit makes the file read again (and now it no longer matches)
    std::thread::sleep(std::time::Duration::from_millis(30));
    put(&w.root, "contract.txt", sentences(77, 300).join("\n").as_bytes());
    let third = run_scan(&store, &cfg(&w.root, 75), &CancelToken::new(), None).unwrap();
    assert_eq!(third.stats.docs_read, 1);
    assert!(names(&third).iter().all(|g| !g.contains("contract.txt")));
    // a "full check" reads everything again
    let mut c = cfg(&w.root, 75);
    c.full_verify = true;
    let full = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert!(full.stats.docs_read >= 9);
}

#[test]
fn the_document_stage_is_off_unless_asked_for() {
    let w = world();
    let store = Store::open_in_memory().unwrap();
    let mut c = cfg(&w.root, 75);
    c.doc_similarity = None;
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert!(out.similar_groups.is_empty());
    assert_eq!(out.stats.docs_read, 0);
}
