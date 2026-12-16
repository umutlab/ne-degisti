//! Changes made to a loaded PDF before text extraction, working around what
//! `pdf-extract` 0.12 would otherwise silently drop or misread.
use pdf_extract::content::{Content, Operation};
use pdf_extract::{Dictionary, Object, ObjectId, Stream, decode_text_string};

/// Makes the fixes that apply to the whole file.
pub fn prepare(doc: &mut pdf_extract::Document) {
    expand_width_ranges(doc);
    rewrite_forms(doc);
    rewrite_pages(doc);
}

/// True if a content stream of the page cannot be unpacked, which the parser
/// would treat as an empty page.
pub fn is_damaged(doc: &pdf_extract::Document, page: ObjectId) -> bool {
    doc.get_page_contents(page).into_iter().any(|id| {
        let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
            return true;
        };
        match stream.decompressed_content() {
            // An empty result from a handful of bytes is a real empty stream.
            Ok(data) => data.is_empty() && stream.content.len() > 8 && stream.filters().is_ok(),
            Err(_) => true,
        }
    })
}

/// Text that lives outside the page content: filled form fields and typed notes.
pub fn annotation_text(doc: &pdf_extract::Document, page: ObjectId) -> String {
    let mut out = String::new();
    let annotations = doc
        .get_dictionary(page)
        .and_then(|p| p.get(b"Annots"))
        .map(|a| resolve(doc, a));
    let Ok(Ok(annotations)) = annotations.map(Object::as_array) else {
        return out;
    };
    for annotation in annotations {
        let Ok(dict) = resolve(doc, annotation).as_dict() else {
            continue;
        };
        let (label, value) = match dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Widget") => (field(doc, dict, b"T"), field(doc, dict, b"V")),
            Ok(b"FreeText") => (None, dict.get(b"Contents").ok()),
            _ => continue,
        };
        let Some(value) = value.and_then(|v| plain(doc, v)) else {
            continue;
        };
        let label = label
            .and_then(|l| plain(doc, l))
            .unwrap_or_else(|| "Not".into());
        out.push_str(&format!("\n[{label}] {value}"));
    }
    out
}

/// Form fields inherit entries from their parents.
fn field<'a>(
    doc: &'a pdf_extract::Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Object> {
    let mut current = dict;
    for _ in 0..MAX_DEPTH {
        if let Ok(value) = current.get(key) {
            return Some(value);
        }
        current = resolve(doc, current.get(b"Parent").ok()?).as_dict().ok()?;
    }
    None
}

fn plain(doc: &pdf_extract::Document, object: &Object) -> Option<String> {
    let text = match resolve(doc, object) {
        // Check boxes and radio buttons store the chosen option as a name.
        Object::Name(name) if name != b"Off" => String::from_utf8_lossy(name).into_owned(),
        value @ Object::String(..) => decode_text_string(value).ok()?,
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// `'` and `"` show text on a new line, but the parser ignores them. Spells
/// them out with the operators it does know.
fn spell_out_quotes(operations: Vec<Operation>) -> Vec<Operation> {
    let mut out = Vec::with_capacity(operations.len());
    for mut operation in operations {
        match operation.operator.as_str() {
            "'" => {
                out.push(Operation::new("T*", vec![]));
                operation.operator = "Tj".into();
            }
            "\"" if operation.operands.len() == 3 => {
                let text = operation.operands.split_off(2);
                let mut spacing = operation.operands.into_iter();
                out.extend(spacing.next().map(|w| Operation::new("Tw", vec![w])));
                out.extend(spacing.next().map(|c| Operation::new("Tc", vec![c])));
                out.push(Operation::new("T*", vec![]));
                operation = Operation::new("Tj", text);
            }
            _ => {}
        }
        out.push(operation);
    }
    out
}

fn has_quotes(operations: &[Operation]) -> bool {
    operations
        .iter()
        .any(|o| o.operator == "'" || o.operator == "\"")
}

fn rewrite_pages(doc: &mut pdf_extract::Document) {
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for page in pages {
        // Damaged pages are left alone so that they are still reported.
        if is_damaged(doc, page) {
            continue;
        }
        let Ok(data) = doc.get_page_content(page) else {
            continue;
        };
        let Ok(content) = Content::decode(&data) else {
            continue;
        };
        if !has_quotes(&content.operations) {
            continue;
        }
        let operations = spell_out_quotes(content.operations);
        let Ok(data) = (Content { operations }).encode() else {
            continue;
        };
        let stream = doc.add_object(Stream::new(Dictionary::new(), data));
        if let Ok(page) = doc.get_dictionary_mut(page) {
            page.set("Contents", stream);
        }
    }
}

/// Form objects get the quote fix, and their fonts get names of their own: the
/// parser caches fonts by name, so a form reusing "F1" got the page's font.
fn rewrite_forms(doc: &mut pdf_extract::Document) {
    let forms: Vec<_> = doc
        .objects
        .iter()
        .filter_map(|(&id, object)| Some((id, rewritten_form(doc, id, object.as_stream().ok()?)?)))
        .collect();
    for (id, form) in forms {
        doc.objects.insert(id, Object::Stream(form));
    }
}

fn rewritten_form(doc: &pdf_extract::Document, id: ObjectId, stream: &Stream) -> Option<Stream> {
    let subtype = stream.dict.get(b"Subtype").and_then(Object::as_name).ok()?;
    if subtype != b"Form" {
        return None;
    }
    let data = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    let mut operations = Content::decode(&data).ok()?.operations;

    let resources = stream
        .dict
        .get(b"Resources")
        .ok()
        .and_then(|r| resolve(doc, r).as_dict().ok());
    let fonts = resources
        .and_then(|r| r.get(b"Font").ok())
        .and_then(|f| resolve(doc, f).as_dict().ok());
    if fonts.is_none() && !has_quotes(&operations) {
        return None;
    }

    let mut copy = stream.clone();
    if let (Some(resources), Some(fonts)) = (resources, fonts) {
        let suffix = format!("~{}", id.0);
        // Old names stay for nested forms that inherit these resources.
        let mut renamed = fonts.clone();
        for (name, font) in fonts.iter() {
            renamed.set([name.as_slice(), suffix.as_bytes()].concat(), font.clone());
        }
        for operation in operations.iter_mut().filter(|o| o.operator == "Tf") {
            if let Some(Object::Name(name)) = operation.operands.first_mut()
                && fonts.has(name)
            {
                name.extend_from_slice(suffix.as_bytes());
            }
        }
        let mut resources = resources.clone();
        resources.set("Font", renamed);
        copy.dict.set("Resources", resources);
    }
    let operations = spell_out_quotes(operations);
    copy.set_plain_content((Content { operations }).encode().ok()?);
    Some(copy)
}

fn resolve<'a>(doc: &'a pdf_extract::Document, object: &'a Object) -> &'a Object {
    doc.dereference(object).map_or(object, |(_, target)| target)
}

/// Nesting searched for dictionaries written inline, and for field parents.
const MAX_DEPTH: usize = 8;

/// Most glyph widths expanded per font; CIDs are 16 bit.
const MAX_WIDTHS: i64 = 65_536;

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
}
