//! Plain text report of the differences.
use crate::diff::{Comparison, Kind};
use std::fmt::Write;

pub fn to_text(cmp: &Comparison, old_name: &str, new_name: &str, warnings: &[String]) -> String {
    let s = cmp.stats;
    let mut out = format!(
        "Ne Değişti raporu\nEski: {old_name}\nYeni: {new_name}\n\
         Değişen: {}  Eklenen: {}  Silinen: {}\n\n",
        s.changed, s.added, s.removed
    );
    for warning in warnings {
        let _ = writeln!(out, "UYARI: {warning}");
    }
    if s.changed + s.added + s.removed == 0 {
        out.push_str(if warnings.is_empty() {
            "Fark bulunamadı.\n"
        } else {
            "Okunabilen metinde fark yok; yukarıdaki uyarılara bakın.\n"
        });
        return out;
    }
    for row in cmp.rows.iter().filter(|r| r.kind != Kind::Same) {
        let title = match row.kind {
            Kind::Added => "EKLENDİ",
            Kind::Removed => "SİLİNDİ",
            _ => "DEĞİŞTİ",
        };
        let page = row.new.as_ref().or(row.old.as_ref()).map_or(0, |c| c.page);
        // Writing to a String cannot fail.
        let _ = writeln!(out, "[{title}] Sayfa {page}");
        if let Some(old) = &row.old {
            let _ = writeln!(out, "  - {}", old.text());
        }
        if let Some(new) = &row.new {
            let _ = writeln!(out, "  + {}", new.text());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::compare;

    #[test]
    fn lists_only_the_differences_with_pages() {
        let c = compare(
            &["aynı satır\nfiyat on lira\nsilinecek olan".to_string()],
            &["aynı satır\nfiyat yirmi lira".to_string()],
        );
        let r = to_text(&c, "eski.pdf", "yeni.pdf", &[]);
        assert!(r.contains("eski.pdf") && r.contains("yeni.pdf"));
        assert!(r.contains("fiyat on lira") && r.contains("fiyat yirmi lira"));
        assert!(r.contains("silinecek olan"));
        assert!(!r.contains("aynı satır"));
        assert!(r.contains("Sayfa 1"));
    }

    #[test]
    fn says_so_when_nothing_changed() {
        let c = compare(&["a".to_string()], &["a".to_string()]);
        assert!(to_text(&c, "a.pdf", "b.pdf", &[]).contains("Fark bulunamadı"));
    }

    #[test]
    fn never_claims_no_difference_without_mentioning_unread_parts() {
        let c = compare(&["a".to_string()], &["a".to_string()]);
        let r = to_text(&c, "a.pdf", "b.pdf", &["2. sayfa okunamadı".to_string()]);
        assert!(r.contains("2. sayfa okunamadı"));
        assert!(!r.contains("Fark bulunamadı"));
    }
}
