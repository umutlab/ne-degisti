use ne_degisti::extract::{Document, ExtractError, extract, from_wire, to_wire};
use pdf_extract::{
    Object, Stream,
    content::{Content, Operation},
    dictionary,
};
use std::path::PathBuf;

fn write_temp(name: &str, bytes: &[u8]) -> PathBuf {
    let path = std::env::temp_dir().join(format!("nd-test-{}-{name}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    path
}

/// Builds a real PDF with one Helvetica text line per page.
fn pdf(pages: &[&str]) -> Vec<u8> {
    let mut doc = pdf_extract::Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let resources_id = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
    let kids: Vec<Object> = pages
        .iter()
        .map(|text| {
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec!["F1".into(), 12.into()]),
                    Operation::new("Td", vec![50.into(), 700.into()]),
                    Operation::new("Tj", vec![Object::string_literal(*text)]),
                    Operation::new("ET", vec![]),
                ],
            };
            let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
            doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            })
            .into()
        })
        .collect();
    let count = kids.len() as u32;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => count, "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn reads_text_page_by_page_in_order() {
    let path = write_temp("ok.pdf", &pdf(&["first page", "second page", "third page"]));
    let doc = extract(&path).unwrap();
    let text: Vec<&str> = doc.pages.iter().map(|p| p.trim()).collect();
    assert_eq!(text, ["first page", "second page", "third page"]);
    assert!(doc.failed_pages.is_empty());
}

#[test]
fn rejects_non_pdf_and_missing_files() {
    let path = write_temp("no.pdf", b"hello, I am a text file");
    assert_eq!(extract(&path), Err(ExtractError::NotPdf));
    assert_eq!(
        extract(&path.with_extension("missing")),
        Err(ExtractError::Unreadable)
    );
}

#[test]
fn damaged_pdf_is_an_error_not_a_crash() {
    let path = write_temp("bad.pdf", b"%PDF-1.7\n\x00\x01garbage garbage");
    assert_eq!(extract(&path), Err(ExtractError::Broken));
}

#[test]
fn results_survive_the_worker_protocol() {
    let ok = Ok(Document {
        pages: vec!["ş \"x\"\n".into()],
        failed_pages: vec![2],
    });
    assert_eq!(from_wire(&to_wire(&ok)), ok);
    let err = Err(ExtractError::Encrypted);
    assert_eq!(from_wire(&to_wire(&err)), err);
    assert_eq!(from_wire("half a js"), Err(ExtractError::Broken));
}
