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
        garbled_pages: vec![3],
    });
    assert_eq!(from_wire(&to_wire(&ok)), ok);
    let err = Err(ExtractError::Encrypted);
    assert_eq!(from_wire(&to_wire(&err)), err);
    assert_eq!(from_wire("half a js"), Err(ExtractError::Broken));
}

fn encrypted(user_password: &str) -> Vec<u8> {
    use pdf_extract::{EncryptionState, EncryptionVersion, Permissions};
    let mut doc = pdf_extract::Document::load_mem(&pdf(&["secret text"])).unwrap();
    let id = Object::string_literal("0123456789abcdef");
    doc.trailer.set("ID", vec![id.clone(), id]);
    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner",
        user_password,
        key_length: 128,
        permissions: Permissions::all(),
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn restricted_pdf_without_an_open_password_is_read() {
    let path = write_temp("restricted.pdf", &encrypted(""));
    let doc = extract(&path).unwrap();
    assert_eq!(doc.pages[0].trim(), "secret text");
}

#[test]
fn password_protected_pdf_says_so() {
    let path = write_temp("locked.pdf", &encrypted("1234"));
    assert_eq!(extract(&path), Err(ExtractError::Encrypted));
}

/// One page with the given content operations, in a PDF that `extra` may extend.
fn custom_page(
    operations: Vec<Operation>,
    extra: impl FnOnce(&mut pdf_extract::Document, &mut pdf_extract::Dictionary),
) -> pdf_extract::Document {
    let mut doc = pdf_extract::Document::load_mem(&pdf(&["base"])).unwrap();
    let page_id = *doc.get_pages().values().next().unwrap();
    let content = Content { operations }.encode().unwrap();
    let content_id = doc.add_object(Stream::new(dictionary! {}, content));
    let mut page = doc.get_dictionary(page_id).unwrap().clone();
    page.set("Contents", content_id);
    extra(&mut doc, &mut page);
    doc.objects.insert(page_id, Object::Dictionary(page));
    doc
}

fn read(name: &str, mut doc: pdf_extract::Document) -> Document {
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    extract(&write_temp(name, &out)).unwrap()
}

fn show(operator: &str, operands: Vec<Object>) -> Vec<Operation> {
    vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 12.into()]),
        Operation::new("Td", vec![50.into(), 700.into()]),
        Operation::new("TL", vec![14.into()]),
        Operation::new(operator, operands),
        Operation::new("ET", vec![]),
    ]
}

#[test]
fn text_shown_with_quote_operators_is_read() {
    let mut operations = show("'", vec![Object::string_literal("quoted")]);
    operations.insert(
        5,
        Operation::new(
            "\"",
            vec![0.into(), 0.into(), Object::string_literal("double")],
        ),
    );
    let doc = read("quote.pdf", custom_page(operations, |_, _| {}));
    assert!(doc.pages[0].contains("quoted"), "{:?}", doc.pages);
    assert!(doc.pages[0].contains("double"), "{:?}", doc.pages);
}

#[test]
fn filled_form_fields_are_part_of_the_text() {
    let ops = show("Tj", vec![Object::string_literal("Ad:")]);
    let doc = custom_page(ops, |doc, page| {
        let field = doc.add_object(dictionary! {
            "Subtype" => "Widget", "FT" => "Tx",
            "T" => Object::string_literal("ad"),
            "V" => Object::string_literal("Ayse"),
        });
        page.set("Annots", vec![field.into()]);
    });
    assert!(read("form.pdf", doc).pages[0].contains("Ayse"));
}

#[test]
fn a_form_object_uses_its_own_font_even_with_a_reused_name() {
    let mut ops = show("Tj", vec![Object::string_literal("outer")]);
    ops.push(Operation::new("Do", vec!["X1".into()]));
    let doc = custom_page(ops, |doc, page| {
        // Also called F1, but a different font: it maps "A" to the letter alpha.
        let other = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            "Encoding" => dictionary! {
                "Differences" => vec![65.into(), "alpha".into()],
            },
        });
        let inner = Content {
            operations: show("Tj", vec![Object::string_literal("A")]),
        };
        let form = doc.add_object(Stream::new(
            dictionary! {
                "Subtype" => "Form",
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => other } },
            },
            inner.encode().unwrap(),
        ));
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        });
        page.set(
            "Resources",
            dictionary! {
                "Font" => dictionary! { "F1" => font },
                "XObject" => dictionary! { "X1" => form },
            },
        );
    });
    let text = read("xobject.pdf", doc).pages.remove(0);
    assert!(text.contains('α'), "{text:?}");
}

#[test]
fn glyphs_that_cannot_be_decoded_are_reported() {
    let ops = show(
        "Tj",
        vec![Object::String(
            vec![0, 65, 0, 66],
            pdf_extract::StringFormat::Hexadecimal,
        )],
    );
    let doc = custom_page(ops, |doc, page| {
        let descriptor = doc.add_object(dictionary! { "Type" => "FontDescriptor" });
        let cid = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "X",
            "FontDescriptor" => descriptor,
        });
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "X",
            "Encoding" => "Identity-H", "DescendantFonts" => vec![cid.into()],
        });
        page.set(
            "Resources",
            dictionary! { "Font" => dictionary! { "F1" => font } },
        );
    });
    assert_eq!(read("glyphs.pdf", doc).garbled_pages, [1]);
}

#[test]
fn a_page_with_a_corrupt_stream_is_marked_unreadable() {
    let mut doc = pdf_extract::Document::load_mem(&pdf(&["good page", "bad page"])).unwrap();
    let page_id = doc.get_pages()[&2];
    let broken = doc.add_object(
        Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            b"not zlib at all".to_vec(),
        )
        .with_compression(false),
    );
    doc.get_dictionary_mut(page_id)
        .unwrap()
        .set("Contents", broken);
    assert_eq!(read("corrupt.pdf", doc).failed_pages, [2]);
}
