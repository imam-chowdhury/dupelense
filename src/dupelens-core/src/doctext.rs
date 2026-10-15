//! The text of a document file, so that documents can be matched by what they say (see `docsim`).
//!
//! Supported: PDF (text layer only; scanned pages need OCR, which is not done), Word/PowerPoint/Excel (docx, pptx, xlsx and their macro
//! variants), OpenDocument (odt, ods, odp), EPUB, RTF and plain text (txt, md, csv, tex). Old binary Office files (doc, xls, ppt) are not
//! supported.
//!
//! PDF parsing is third-party code that can meet damaged files, so the app runs it in a helper process with a time limit (the same
//! executable started with `--extract-text <file>`); everything else is read in this process.

use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

pub const TEXT_EXT: &[&str] = &["pdf", "docx", "docm", "pptx", "pptm", "xlsx", "xlsm", "odt", "ods", "odp", "epub", "txt", "md", "csv", "rtf", "tex"];

/// Longest text kept per file (the start of a document says enough to tell documents apart).
pub const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// Biggest single part read out of a zip container (guards against zip bombs).
const MAX_ENTRY_BYTES: u64 = 48 * 1024 * 1024;
/// Biggest file looked at.
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// How long the helper may take for one PDF.
pub const HELPER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum TextError {
    Unsupported,
    TooLarge,
    Unreadable(String),
}

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TextError::Unsupported => f.write_str("this kind of document cannot be read"),
            TextError::TooLarge => f.write_str("file too large to read its text"),
            TextError::Unreadable(m) => write!(f, "text could not be read: {m}"),
        }
    }
}

pub fn supports(path: &Path) -> bool {
    TEXT_EXT.contains(&crate::kinds::ext_of(path).as_str())
}

fn cap(mut s: String) -> String {
    if s.len() > MAX_TEXT_BYTES {
        let mut n = MAX_TEXT_BYTES;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
    }
    s
}

// ---------------------------------------------------------------- plain text

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
        '\u{9d}', 'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

/// Bytes of a text file as text: UTF-8 (with or without BOM), UTF-16 with BOM, otherwise Windows-1252.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| cp1252(b)).collect(),
    }
}

fn read_capped(path: &Path, limit: u64) -> Result<Vec<u8>, TextError> {
    let f = std::fs::File::open(path).map_err(|e| TextError::Unreadable(e.to_string()))?;
    let mut v = vec![];
    f.take(limit).read_to_end(&mut v).map_err(|e| TextError::Unreadable(e.to_string()))?;
    Ok(v)
}

// ---------------------------------------------------------------- XML (docx, pptx, xlsx, odf, epub)

fn is_break_tag(name: &str) -> bool {
    matches!(
        name,
        "w:p" | "w:tc" | "w:tr" | "w:tab" | "w:br" | "w:cr" | "a:p" | "a:br" | "si" | "text:p" | "text:h" | "text:s" | "text:tab" | "text:line-break" | "text:list-item"
            | "table:table-cell" | "table:table-row" | "p" | "div" | "br" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "td" | "th" | "tr" | "title" | "section" | "article"
    )
}

fn is_skipped_content(name: &str) -> bool {
    matches!(name, "w:instrText" | "w:delText" | "rPh" | "script" | "style")
}

fn decode_entity(ent: &str) -> Option<char> {
    match ent {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let n = ent.strip_prefix('#')?;
            let code = if let Some(h) = n.strip_prefix('x').or_else(|| n.strip_prefix('X')) { u32::from_str_radix(h, 16).ok()? } else { n.parse().ok()? };
            char::from_u32(code)
        }
    }
}

/// Text of an XML/HTML document: tags disappear (so text split into runs stays in one word), paragraph-like ends become spaces.
pub fn xml_text(xml: &str) -> String {
    let b = xml.as_bytes();
    let mut out = String::with_capacity(xml.len() / 3);
    let mut i = 0;
    let mut skip_depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'<' => {
                if xml[i..].starts_with("<!--") {
                    i = xml[i..].find("-->").map(|p| i + p + 3).unwrap_or(b.len());
                    continue;
                }
                if xml[i..].starts_with("<![CDATA[") {
                    let end = xml[i..].find("]]>").map(|p| i + p).unwrap_or(b.len());
                    if skip_depth == 0 {
                        out.push_str(&xml[i + 9..end]);
                    }
                    i = (end + 3).min(b.len());
                    continue;
                }
                let end = match xml[i..].find('>') {
                    Some(p) => i + p,
                    None => break,
                };
                let tag = &xml[i + 1..end];
                i = end + 1;
                if tag.starts_with('?') || tag.starts_with('!') {
                    continue;
                }
                let closing = tag.starts_with('/');
                let self_closing = tag.ends_with('/');
                let name_part = tag.trim_start_matches('/');
                let name = name_part.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
                if is_skipped_content(name) {
                    if closing {
                        skip_depth = skip_depth.saturating_sub(1);
                    } else if !self_closing {
                        skip_depth += 1;
                    }
                    continue;
                }
                if is_break_tag(name) && (closing || self_closing) && skip_depth == 0 {
                    out.push(' ');
                }
            }
            b'&' => {
                if let Some(semi) = xml[i..].find(';').filter(|&p| p <= 10) {
                    if let Some(c) = decode_entity(&xml[i + 1..i + semi]) {
                        if skip_depth == 0 {
                            out.push(c);
                        }
                        i += semi + 1;
                        continue;
                    }
                }
                if skip_depth == 0 {
                    out.push('&');
                }
                i += 1;
            }
            _ => {
                let next = xml[i..].find(['<', '&']).map(|p| i + p).unwrap_or(b.len());
                if skip_depth == 0 {
                    out.push_str(&xml[i..next]);
                }
                i = next;
            }
        }
    }
    out
}

fn zip_part(z: &mut zip::ZipArchive<std::io::BufReader<std::fs::File>>, name: &str) -> Option<String> {
    let f = z.by_name(name).ok()?;
    let mut v = vec![];
    f.take(MAX_ENTRY_BYTES).read_to_end(&mut v).ok()?;
    Some(String::from_utf8_lossy(&v).into_owned())
}

fn zip_names(z: &zip::ZipArchive<std::io::BufReader<std::fs::File>>) -> Vec<String> {
    z.file_names().filter_map(|n| n.ok().map(|c| c.into_owned())).collect()
}

fn number_in(name: &str) -> u64 {
    name.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)
}

fn extract_zip_based(path: &Path, ext: &str) -> Result<String, TextError> {
    let f = std::fs::File::open(path).map_err(|e| TextError::Unreadable(e.to_string()))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| TextError::Unreadable(e.to_string()))?;
    let names = zip_names(&z);
    let mut text = String::new();
    match ext {
        "docx" | "docm" => {
            text = xml_text(&zip_part(&mut z, "word/document.xml").ok_or_else(|| TextError::Unreadable("no document part".into()))?);
        }
        "pptx" | "pptm" => {
            let mut slides: Vec<&String> = names.iter().filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).collect();
            slides.sort_by_key(|n| number_in(n));
            for n in slides {
                if let Some(x) = zip_part(&mut z, n) {
                    text.push_str(&xml_text(&x));
                    text.push(' ');
                }
                if text.len() > MAX_TEXT_BYTES {
                    break;
                }
            }
        }
        "xlsx" | "xlsm" => {
            if let Some(x) = zip_part(&mut z, "xl/sharedStrings.xml") {
                text = xml_text(&x);
            }
        }
        "odt" | "ods" | "odp" => {
            text = xml_text(&zip_part(&mut z, "content.xml").ok_or_else(|| TextError::Unreadable("no content part".into()))?);
        }
        "epub" => {
            let mut pages: Vec<&String> = names.iter().filter(|n| n.ends_with(".xhtml") || n.ends_with(".html") || n.ends_with(".htm")).collect();
            pages.sort();
            for n in pages {
                if let Some(x) = zip_part(&mut z, n) {
                    text.push_str(&xml_text(&x));
                    text.push(' ');
                }
                if text.len() > MAX_TEXT_BYTES {
                    break;
                }
            }
        }
        _ => return Err(TextError::Unsupported),
    }
    Ok(text)
}

// ---------------------------------------------------------------- RTF

/// Plain text of an RTF document (control words, fonts, colour tables and pictures are dropped).
pub fn rtf_text(rtf: &str) -> String {
    let b = rtf.as_bytes();
    let mut out = String::new();
    let mut depth = 0i32;
    let mut skip_from: Option<i32> = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'{' => {
                depth += 1;
                // destinations that are not text
                let rest = &rtf[i + 1..];
                if skip_from.is_none() && (rest.starts_with("\\*") || ["\\fonttbl", "\\colortbl", "\\stylesheet", "\\info", "\\pict", "\\header", "\\footer", "\\themedata"].iter().any(|d| rest.starts_with(d))) {
                    skip_from = Some(depth);
                }
                i += 1;
            }
            b'}' => {
                if skip_from == Some(depth) {
                    skip_from = None;
                }
                depth -= 1;
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= b.len() {
                    break;
                }
                match b[i] {
                    b'\\' | b'{' | b'}' => {
                        if skip_from.is_none() {
                            out.push(b[i] as char);
                        }
                        i += 1;
                    }
                    b'\'' => {
                        if let Some(v) = rtf.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                            if skip_from.is_none() {
                                out.push(cp1252(v));
                            }
                        }
                        i += 3;
                    }
                    b'a'..=b'z' | b'A'..=b'Z' => {
                        let start = i;
                        while i < b.len() && b[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        let word = &rtf[start..i];
                        let num_start = i;
                        if i < b.len() && (b[i] == b'-' || b[i].is_ascii_digit()) {
                            i += 1;
                            while i < b.len() && b[i].is_ascii_digit() {
                                i += 1;
                            }
                        }
                        let num: Option<i32> = rtf[num_start..i].parse().ok();
                        if i < b.len() && b[i] == b' ' {
                            i += 1;
                        }
                        if skip_from.is_none() {
                            match word {
                                "par" | "line" | "tab" | "cell" | "row" | "sect" | "page" => out.push(' '),
                                "u" => {
                                    if let Some(n) = num {
                                        let code = if n < 0 { (n + 65536) as u32 } else { n as u32 };
                                        if let Some(ch) = char::from_u32(code) {
                                            out.push(ch);
                                        }
                                        // the ANSI fallback character that follows \uN is not text
                                        if i < b.len() && b[i] != b'\\' && b[i] != b'{' && b[i] != b'}' {
                                            i += 1;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            b'\r' | b'\n' => i += 1,
            _ => {
                let next = rtf[i..].find(['{', '}', '\\', '\r', '\n']).map(|p| i + p).unwrap_or(b.len());
                if skip_from.is_none() {
                    out.push_str(&rtf[i..next]);
                }
                i = next;
            }
        }
    }
    out
}

// ---------------------------------------------------------------- PDF

/// The Windows-1252 byte of a character, if it has one.
fn cp1252_byte(c: char) -> Option<u8> {
    let u = c as u32;
    if u < 0x80 || (0xA0..=0xFF).contains(&u) {
        return Some(u as u8);
    }
    (0x80u8..=0x9F).find(|&b| cp1252(b) == c)
}

/// Some PDF writers give text whose UTF-8 bytes were read as Windows-1252 ("à¦¬à¦¾..." instead of "বা..."), typical for
/// Bengali, Hindi, Arabic and similar scripts. If turning every character back into its byte gives valid UTF-8, that is the
/// real text; ordinary Latin text with accents is never valid UTF-8 that way, so it is left alone.
pub fn repair_mojibake(text: &str) -> String {
    let non_ascii = text.chars().filter(|c| !c.is_ascii()).count();
    if non_ascii < 3 {
        return text.to_string();
    }
    let mut bytes = Vec::with_capacity(text.len());
    for c in text.chars() {
        match cp1252_byte(c) {
            Some(b) => bytes.push(b),
            None => return text.to_string(), // a character that is not a byte: this is real text
        }
    }
    match String::from_utf8(bytes) {
        Ok(fixed) if fixed.chars().filter(|c| !c.is_ascii()).count() < non_ascii => fixed,
        _ => text.to_string(),
    }
}

fn extract_pdf(path: &Path) -> Result<String, TextError> {
    match std::panic::catch_unwind(|| pdf_extract::extract_text(path)) {
        Ok(Ok(t)) => Ok(repair_mojibake(&t)),
        Ok(Err(e)) => Err(TextError::Unreadable(e.to_string())),
        Err(_) => Err(TextError::Unreadable("the PDF reader failed on this file".into())),
    }
}

// ---------------------------------------------------------------- entry points

/// Text of a document, read in this process. (For PDFs prefer [`extract_text_isolated`] in a program that must not crash.)
pub fn extract_text(path: &Path) -> Result<String, TextError> {
    let ext = crate::kinds::ext_of(path);
    if !TEXT_EXT.contains(&ext.as_str()) {
        return Err(TextError::Unsupported);
    }
    let len = std::fs::metadata(path).map_err(|e| TextError::Unreadable(e.to_string()))?.len();
    if len > MAX_FILE_BYTES {
        return Err(TextError::TooLarge);
    }
    let text = match ext.as_str() {
        "pdf" => extract_pdf(path)?,
        "txt" | "md" | "csv" | "tex" => decode_text(&read_capped(path, MAX_TEXT_BYTES as u64)?),
        "rtf" => rtf_text(&decode_text(&read_capped(path, 16 * 1024 * 1024)?)),
        _ => extract_zip_based(path, &ext)?,
    };
    Ok(cap(text))
}

/// Text of a document; PDFs are read by `helper` (an executable that understands `--extract-text <file>`) with a time limit, so that a
/// damaged file can neither hang nor crash the caller. Without a helper everything is read in this process.
pub fn extract_text_isolated(path: &Path, helper: Option<&Path>) -> Result<String, TextError> {
    match helper {
        Some(h) if crate::kinds::ext_of(path) == "pdf" => run_helper(h, path),
        _ => extract_text(path),
    }
}

fn run_helper(helper: &Path, path: &Path) -> Result<String, TextError> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let len = std::fs::metadata(path).map_err(|e| TextError::Unreadable(e.to_string()))?.len();
    if len > MAX_FILE_BYTES {
        return Err(TextError::TooLarge);
    }
    let mut child = Command::new(helper)
        .arg("--extract-text")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| TextError::Unreadable(format!("could not start the text reader: {e}")))?;
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut v = vec![];
        let _ = (&mut stdout).take(MAX_TEXT_BYTES as u64 + 16).read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > HELPER_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(TextError::Unreadable(e.to_string())),
        }
    };
    let bytes = reader.join().unwrap_or_default();
    match status {
        None => Err(TextError::Unreadable("reading the PDF took too long".into())),
        Some(s) if s.success() => Ok(cap(String::from_utf8_lossy(&bytes).into_owned())),
        Some(_) => Err(TextError::Unreadable("the PDF could not be read".into())),
    }
}

/// What `--extract-text <file>` does: print the text and exit with 0, or exit with 2.
pub fn helper_main(path: &Path) -> i32 {
    use std::io::Write;
    match extract_text(path) {
        Ok(t) => {
            let mut out = std::io::stdout().lock();
            if out.write_all(t.as_bytes()).and_then(|_| out.flush()).is_ok() { 0 } else { 3 }
        }
        Err(_) => 2,
    }
}

/// Text that is mostly accented-Latin look-alikes of another script's bytes (what a PDF reader returns for fonts it cannot map).
/// Such text still fingerprints consistently between files made the same way, but it is not worth showing.
pub fn looks_garbled(text: &str) -> bool {
    let (mut non_ascii, mut latin_lookalike) = (0usize, 0usize);
    for c in text.chars() {
        if !c.is_ascii() {
            non_ascii += 1;
            let u = c as u32;
            if (0xA0..=0xFF).contains(&u) || cp1252_byte(c).is_some() {
                latin_lookalike += 1;
            }
        }
    }
    non_ascii >= 20 && latin_lookalike * 10 >= non_ascii * 9 && text.chars().filter(|c| *c == 'à' || *c == 'Ã' || *c == 'Ø' || *c == 'Ù').count() * 6 >= non_ascii
}

/// A short readable excerpt for the preview panel (first words, whitespace collapsed).
pub fn excerpt(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut last_space = true;
    for c in text.chars() {
        if out.chars().count() >= max_chars {
            out.push('…');
            break;
        }
        if c.is_whitespace() || c.is_control() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(c);
            last_space = false;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opt = zip::write::SimpleFileOptions::default();
            for (n, c) in parts {
                w.start_file(*n, opt).unwrap();
                w.write_all(c.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn xml_text_keeps_split_words_together_and_separates_paragraphs() {
        let x = r#"<w:p><w:r><w:t>Hel</w:t></w:r><w:r><w:t>lo wor</w:t></w:r><w:r><w:t>ld</w:t></w:r></w:p><w:p><w:r><w:t>Tom &amp; Jerry &#x41;</w:t></w:r></w:p>"#;
        assert_eq!(xml_text(x).split_whitespace().collect::<Vec<_>>(), vec!["Hello", "world", "Tom", "&", "Jerry", "A"]);
        assert_eq!(xml_text("<a>x<w:delText>secret</w:delText>y</a>"), "xy");
        assert_eq!(xml_text("<![CDATA[a < b]]><!-- c -->d"), "a < bd");
    }

    #[test]
    fn office_and_open_document_text() {
        let d = tempfile::tempdir().unwrap();
        let docx = d.path().join("a.docx");
        std::fs::write(&docx, zip_with(&[("word/document.xml", "<w:document><w:p><w:r><w:t>Quarterly</w:t></w:r><w:r><w:t> report</w:t></w:r></w:p></w:document>")])).unwrap();
        assert_eq!(extract_text(&docx).unwrap().trim(), "Quarterly report");
        let pptx = d.path().join("a.pptx");
        std::fs::write(&pptx, zip_with(&[("ppt/slides/slide10.xml", "<a:p><a:t>ten</a:t></a:p>"), ("ppt/slides/slide2.xml", "<a:p><a:t>two</a:t></a:p>")])).unwrap();
        assert_eq!(extract_text(&pptx).unwrap().split_whitespace().collect::<Vec<_>>(), vec!["two", "ten"], "slides in numeric order");
        let xlsx = d.path().join("a.xlsx");
        std::fs::write(&xlsx, zip_with(&[("xl/sharedStrings.xml", "<sst><si><t>Name</t></si><si><r><t>Pri</t></r><r><t>ce</t></r></si></sst>")])).unwrap();
        assert_eq!(extract_text(&xlsx).unwrap().split_whitespace().collect::<Vec<_>>(), vec!["Name", "Price"]);
        let odt = d.path().join("a.odt");
        std::fs::write(&odt, zip_with(&[("content.xml", "<office:text><text:p>Hello<text:s/>there</text:p></office:text>")])).unwrap();
        assert_eq!(extract_text(&odt).unwrap().split_whitespace().collect::<Vec<_>>(), vec!["Hello", "there"]);
        let bad = d.path().join("bad.docx");
        std::fs::write(&bad, b"not a zip").unwrap();
        assert!(matches!(extract_text(&bad), Err(TextError::Unreadable(_))));
    }

    #[test]
    fn plain_text_encodings_and_rtf() {
        assert_eq!(decode_text("héllo".as_bytes()), "héllo");
        assert_eq!(decode_text(&[0xEF, 0xBB, 0xBF, b'a']), "a");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode_text(&[b'c', b'a', b'f', 0xE9, 0x93]), "café“", "Windows-1252 when it is not UTF-8");
        let bs = char::from(92u8); // a backslash
        let rtf = format!("{{{bs}rtf1{bs}ansi{{{bs}fonttbl{{{bs}f0 Arial;}}}}{bs}f0{bs}fs24 Hello {bs}b world{bs}b0{bs}par Caf{bs}'e9 {bs}u1234? end}}");
        assert_eq!(rtf_text(&rtf).split_whitespace().collect::<Vec<_>>(), vec!["Hello", "world", "Café", "\u{4d2}", "end"]);
    }

    #[test]
    fn text_read_as_the_wrong_encoding_is_repaired_and_real_text_is_left_alone() {
        let bangla = "বাংলাদেশ আমার দেশ";
        let garbled: String = bangla.as_bytes().iter().map(|&b| cp1252(b)).collect();
        assert_ne!(garbled, bangla);
        assert_eq!(repair_mojibake(&garbled), bangla);
        for real in ["café crème brûlée", "Ünïcödé — “quotes” and … more", bangla, "plain ascii", "naïve Ærø ñ"] {
            assert_eq!(repair_mojibake(real), real, "{real}");
        }
    }

    #[test]
    fn unreadable_scripts_are_recognised_but_real_text_is_not() {
        let bangla = "আমাদের দেশের নাম বাংলাদেশ এবং এর রাজধানী ঢাকা শহর নদী মাতৃক দেশ ".repeat(3);
        // what a PDF reader returns: the UTF-8 bytes as Windows-1252 characters, minus the five undefined bytes
        let garbled: String = bangla.as_bytes().iter().filter(|b| ![0x81u8, 0x8D, 0x8F, 0x90, 0x9D].contains(b)).map(|&b| cp1252(b)).collect();
        assert!(looks_garbled(&garbled));
        assert!(!looks_garbled(&bangla));
        assert!(!looks_garbled(&"Café crème brûlée, Ünïcödé — “quotes” and … more text ".repeat(10)));
        assert!(!looks_garbled("plain ascii text"));
    }

    #[test]
    fn excerpt_is_short_and_clean() {
        assert_eq!(excerpt("  a \n\n b\tc ", 100), "a b c");
        assert!(excerpt(&"word ".repeat(100), 20).ends_with('…'));
    }

    #[test]
    fn unsupported_and_missing_files() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("old.doc");
        std::fs::write(&p, b"x").unwrap();
        assert!(matches!(extract_text(&p), Err(TextError::Unsupported)));
        assert!(!supports(&p));
        assert!(supports(Path::new("X.PDF")));
        assert!(matches!(extract_text(&d.path().join("missing.txt")), Err(TextError::Unreadable(_))));
    }
}
