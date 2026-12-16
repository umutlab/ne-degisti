//! PDF -> text per page. Input files are untrusted.
use pdf_extract::{Object, PlainTextOutput, output_doc_page};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const MAX_FILE_BYTES: u64 = 200 * 1024 * 1024;
const MAX_PAGES: usize = 5000;
const MAX_TEXT_BYTES: usize = 20 * 1024 * 1024;
const MAX_LINES: usize = 200_000;
/// Longest a worker process may take for one file.
const WORKER_TIMEOUT: Duration = Duration::from_secs(90);
/// Cap on what is read back from a worker.
const MAX_WIRE_BYTES: u64 = 128 * 1024 * 1024;
/// First argument that switches the executable into worker mode.
pub const WORKER_FLAG: &str = "--extract";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    pub pages: Vec<String>,
    /// 1-based numbers of pages that could not be read.
    pub failed_pages: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtractError {
    Unreadable,
    TooLarge,
    NotPdf,
    Encrypted,
    Broken,
    TooManyPages,
    Timeout,
    TooMuchText,
    Cancelled,
}

impl ExtractError {
    const ALL: [ExtractError; 9] = [
        Self::Unreadable,
        Self::TooLarge,
        Self::NotPdf,
        Self::Encrypted,
        Self::Broken,
        Self::TooManyPages,
        Self::Timeout,
        Self::TooMuchText,
        Self::Cancelled,
    ];

    pub fn message(self) -> &'static str {
        match self {
            Self::Unreadable => {
                "Dosya okunamadı. Taşınmış ya da başka bir program tarafından kilitlenmiş olabilir."
            }
            Self::TooLarge => "Dosya çok büyük (en fazla 200 MB).",
            Self::NotPdf => "Bu dosya bir PDF değil.",
            Self::Encrypted => {
                "PDF parola korumalı. Parolasız bir kopyasını kaydedip tekrar deneyin."
            }
            Self::Broken => "PDF bozuk ya da desteklenmeyen bir yapıda.",
            Self::TooManyPages => "PDF'de çok fazla sayfa var (en fazla 5000).",
            Self::Timeout => "PDF'i okumak çok uzun sürdü.",
            Self::TooMuchText => "PDF'de karşılaştırılamayacak kadar çok metin var.",
            Self::Cancelled => "Karşılaştırma iptal edildi.",
        }
    }
}

fn read_limited(path: &Path) -> Result<Vec<u8>, ExtractError> {
    let file = std::fs::File::open(path).map_err(|_| ExtractError::Unreadable)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ExtractError::Unreadable)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    Ok(bytes)
}

/// Most glyph widths expanded per font; CIDs are 16 bit.
const MAX_WIDTHS: i64 = 65_536;

fn resolve<'a>(doc: &'a pdf_extract::Document, object: &'a Object) -> &'a Object {
    doc.dereference(object).map_or(object, |(_, target)| target)
}

/// Rewrites a `/W` array so that every entry has the `cid [w ...]` form.
fn as_width_lists(doc: &pdf_extract::Document, widths: &[Object]) -> Vec<Object> {
    let mut out = Vec::new();
    let mut budget = MAX_WIDTHS;
    let mut rest = widths;
    while let [first, second, tail @ ..] = rest {
        let Ok(first) = resolve(doc, first).as_i64() else {
            break;
        };
        match resolve(doc, second) {
            Object::Array(list) => {
                out.push(first.into());
                out.push(list.clone().into());
                rest = tail;
            }
            last => {
                let (Ok(last), [width, after @ ..]) = (last.as_i64(), tail) else {
                    break;
                };
                let count = last.saturating_sub(first).saturating_add(1);
                if first >= 0 && (1..=budget).contains(&count) {
                    budget -= count;
                    let width = resolve(doc, width).clone();
                    out.push(first.into());
                    out.push(vec![width; count as usize].into());
                }
                rest = after;
            }
        }
    }
    out
}

/// Nesting searched for font dictionaries written inline.
const MAX_DEPTH: usize = 8;

/// Returns a copy of `object` with CID width ranges expanded, or `None` if it
/// holds nothing to fix. References are not followed: every indirect object is
/// visited on its own.
fn fixed_widths(doc: &pdf_extract::Document, object: &Object, depth: usize) -> Option<Object> {
    if depth > MAX_DEPTH {
        return None;
    }
    match object {
        Object::Array(items) => {
            let mut copy = None;
            for (index, item) in items.iter().enumerate() {
                if let Some(fixed) = fixed_widths(doc, item, depth + 1) {
                    copy.get_or_insert_with(|| items.clone())[index] = fixed;
                }
            }
            copy.map(Object::Array)
        }
        Object::Dictionary(dict) => {
            let mut copy = None;
            for (key, value) in dict.iter() {
                if let Some(fixed) = fixed_widths(doc, value, depth + 1) {
                    copy.get_or_insert_with(|| dict.clone())
                        .set(key.clone(), fixed);
                }
            }
            let is_cid_font = dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .is_ok_and(|name| name.starts_with(b"CIDFontType"));
            if is_cid_font {
                let widths = dict.get(b"W").map(|w| resolve(doc, w));
                if let Ok(Object::Array(widths)) = widths {
                    let lists = as_width_lists(doc, widths);
                    copy.get_or_insert_with(|| dict.clone()).set("W", lists);
                }
            }
            copy.map(Object::Dictionary)
        }
        _ => None,
    }
}

/// Works around `pdf-extract` 0.12 reading the range form of CID glyph widths
/// (`first last width`) as zero width, which put spaces inside words.
fn expand_width_ranges(doc: &mut pdf_extract::Document) {
    let fixed: Vec<_> = doc
        .objects
        .iter()
        .filter_map(|(&id, object)| Some((id, fixed_widths(doc, object, 0)?)))
        .collect();
    doc.objects.extend(fixed);
}

/// PDFs often store "fi" or "fl" as one glyph; plain letters read and compare better.
fn fold_ligatures(text: String) -> String {
    if !text.chars().any(|c| ('\u{FB00}'..='\u{FB04}').contains(&c)) {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            other => out.push(other),
        }
    }
    out
}

/// Keeps a hostile file from swamping the window with rows.
fn check_text_size(pages: &[String]) -> Result<(), ExtractError> {
    let bytes: usize = pages.iter().map(String::len).sum();
    let lines = || {
        pages
            .iter()
            .flat_map(|p| p.lines())
            .filter(|l| !l.trim().is_empty())
    };
    if bytes > MAX_TEXT_BYTES || lines().nth(MAX_LINES).is_some() {
        return Err(ExtractError::TooMuchText);
    }
    Ok(())
}

fn page_text(doc: &pdf_extract::Document, number: u32) -> Option<String> {
    // The parser panics on some malformed input; one bad page must not lose the rest.
    catch_unwind(AssertUnwindSafe(|| {
        let mut text = String::new();
        {
            let mut output = PlainTextOutput::new(&mut text);
            output_doc_page(doc, &mut output, number).ok()?;
        }
        Some(fold_ligatures(text))
    }))
    .ok()
    .flatten()
}

/// Reads a PDF in this process, pages in parallel.
pub fn extract(path: &Path) -> Result<Document, ExtractError> {
    let bytes = read_limited(path)?;
    let head = &bytes[..bytes.len().min(1024)];
    if !head.windows(5).any(|w| w == b"%PDF-") {
        return Err(ExtractError::NotPdf);
    }
    let doc = catch_unwind(|| {
        let mut doc = pdf_extract::Document::load_mem(&bytes).map_err(|_| ExtractError::Broken)?;
        if doc.is_encrypted() {
            doc.decrypt("").map_err(|_| ExtractError::Encrypted)?;
        }
        expand_width_ranges(&mut doc);
        Ok(doc)
    })
    .map_err(|_| ExtractError::Broken)??;

    let numbers: Vec<u32> = doc.get_pages().keys().copied().collect();
    if numbers.is_empty() {
        return Err(ExtractError::Broken);
    }
    if numbers.len() > MAX_PAGES {
        return Err(ExtractError::TooManyPages);
    }
    let texts: Vec<Option<String>> = numbers.par_iter().map(|&n| page_text(&doc, n)).collect();
    if texts.iter().all(Option::is_none) {
        return Err(ExtractError::Broken);
    }

    let mut result = Document::default();
    for (index, text) in texts.into_iter().enumerate() {
        if text.is_none() {
            result.failed_pages.push(index + 1);
        }
        result.pages.push(text.unwrap_or_default());
    }
    check_text_size(&result.pages)?;
    Ok(result)
}

pub fn to_wire(result: &Result<Document, ExtractError>) -> String {
    match result {
        Ok(doc) => json!({ "pages": doc.pages, "failed": doc.failed_pages }),
        Err(error) => json!({ "error": *error as u8 }),
    }
    .to_string()
}

pub fn from_wire(wire: &str) -> Result<Document, ExtractError> {
    let value: Value = serde_json::from_str(wire).map_err(|_| ExtractError::Broken)?;
    if let Some(code) = value.get("error").and_then(Value::as_u64) {
        let known = ExtractError::ALL.into_iter().find(|e| *e as u64 == code);
        return Err(known.unwrap_or(ExtractError::Broken));
    }
    let array = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_array)
            .ok_or(ExtractError::Broken)
    };
    Ok(Document {
        pages: array("pages")?
            .iter()
            .map(|p| p.as_str().map(str::to_string).ok_or(ExtractError::Broken))
            .collect::<Result<_, _>>()?,
        failed_pages: array("failed")?
            .iter()
            .filter_map(|n| n.as_u64().map(|n| n as usize))
            .collect(),
    })
}

/// Entry point of the worker process: prints the result to stdout.
pub fn run_worker(path: &Path) {
    std::panic::set_hook(Box::new(|_| {}));
    // Deeply nested PDFs need more stack than the default worker threads have.
    // If the pool already exists the defaults are still usable.
    let _ = rayon::ThreadPoolBuilder::new()
        .stack_size(16 * 1024 * 1024)
        .build_global();
    let wire = to_wire(&extract(path));
    // Nothing useful can be done if the parent has already gone away.
    let _ = std::io::stdout().write_all(wire.as_bytes());
}

/// Runs `extract` in a child process so that a hostile or broken PDF
/// (stack overflow, endless loop, decompression bomb) cannot take the window
/// down with it. Setting `cancel` kills the child.
pub fn extract_isolated(path: &Path, cancel: &AtomicBool) -> Result<Document, ExtractError> {
    let exe = std::env::current_exe().map_err(|_| ExtractError::Unreadable)?;
    let mut command = Command::new(exe);
    command
        .arg(WORKER_FLAG)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|_| ExtractError::Unreadable)?;
    crate::sandbox::confine(&child);
    let Some(stdout) = child.stdout.take() else {
        return Err(ExtractError::Broken);
    };
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut wire = String::new();
        let read = stdout.take(MAX_WIRE_BYTES).read_to_string(&mut wire);
        // The receiver is gone only after a timeout.
        let _ = sender.send(read.map(|_| wire));
    });
    let started = Instant::now();
    let answer = loop {
        match receiver.recv_timeout(Duration::from_millis(30)) {
            Ok(answer) => break Ok(answer),
            Err(_) if cancel.load(Ordering::Relaxed) => break Err(ExtractError::Cancelled),
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err(ExtractError::Broken),
            Err(_) if started.elapsed() >= WORKER_TIMEOUT => break Err(ExtractError::Timeout),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    // Both fail harmlessly if the child has already exited.
    if answer.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    match answer? {
        Ok(wire) => from_wire(&wire),
        Err(_) => Err(ExtractError::Broken),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdf_extract::dictionary;

    #[test]
    fn width_ranges_are_rewritten_to_the_list_form() {
        let mut doc = pdf_extract::Document::new();
        let list = doc.add_object(vec![700.into()]);
        let font = doc.add_object(dictionary! {
            "Subtype" => "CIDFontType2",
            "W" => vec![3.into(), 5.into(), 250.into(), 9.into(), Object::Reference(list)],
        });
        expand_width_ranges(&mut doc);
        let widths = doc.get_dictionary(font).unwrap().get(b"W").unwrap();
        let expected: Vec<Object> = vec![
            3.into(),
            vec![250.into(), 250.into(), 250.into()].into(),
            9.into(),
            vec![700.into()].into(),
        ];
        assert_eq!(widths.as_array().unwrap(), &expected);
    }

    #[test]
    fn absurd_width_ranges_are_ignored() {
        let mut doc = pdf_extract::Document::new();
        let font = doc.add_object(dictionary! {
            "Subtype" => "CIDFontType0",
            "W" => vec![0.into(), i64::MAX.into(), 250.into(), 7.into()],
        });
        expand_width_ranges(&mut doc);
        let widths = doc.get_dictionary(font).unwrap().get(b"W").unwrap();
        assert_eq!(widths.as_array().unwrap().len(), 0);
    }

    #[test]
    fn inline_descendant_fonts_are_fixed_too() {
        let mut doc = pdf_extract::Document::new();
        let font = doc.add_object(dictionary! {
            "Subtype" => "Type0",
            "DescendantFonts" => vec![Object::Dictionary(dictionary! {
                "Subtype" => "CIDFontType2",
                "W" => vec![1.into(), 2.into(), 300.into()],
            })],
        });
        expand_width_ranges(&mut doc);
        let outer = doc.get_dictionary(font).unwrap();
        let inner = outer.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
            .as_dict()
            .unwrap();
        assert_eq!(inner.get(b"W").unwrap().as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_document_with_absurd_amounts_of_text_is_refused() {
        assert_eq!(check_text_size(&["kısa".into()]), Ok(()));
        let huge = vec!["x".repeat(MAX_TEXT_BYTES / 2 + 1); 2];
        assert_eq!(check_text_size(&huge), Err(ExtractError::TooMuchText));
        let many = vec!["a\n".repeat(MAX_LINES + 1)];
        assert_eq!(check_text_size(&many), Err(ExtractError::TooMuchText));
    }

    #[test]
    fn ligatures_become_plain_letters() {
        assert_eq!(
            fold_ligatures("taraﬂar ﬁyat oﬃce".into()),
            "taraflar fiyat office"
        );
    }
}
