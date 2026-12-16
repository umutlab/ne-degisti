//! The window: pick two PDFs, see what changed.
use eframe::egui::{
    self, Align, Color32, FontData, FontDefinitions, FontFamily, FontId, Key, Layout, Rect,
    RichText, Sense, TextFormat, pos2, text::LayoutJob, vec2,
};
use ne_degisti::{
    diff::{self, Cell, Comparison, Kind},
    extract::{self, ExtractError},
    layout::wrap,
    report,
    update::{self, UpdateStatus},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Instant, SystemTime},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const FONT_SIZE: f32 = 13.5;
/// Unchanged lines kept around each change in the "only changes" view.
const CONTEXT: usize = 3;
/// Width of the marker + page number column.
const GUTTER: f32 = 64.0;
const PADDING: f32 = 8.0;

struct Outcome {
    comparison: Comparison,
    warnings: Vec<String>,
    seconds: f32,
}

enum State {
    Waiting,
    Working(mpsc::Receiver<Result<Outcome, String>>),
    Done(Outcome),
    Failed(String),
}

enum Update {
    Checking(mpsc::Receiver<UpdateStatus>),
    Done(UpdateStatus),
}

/// One line on screen.
enum Line {
    /// Hidden unchanged rows.
    Gap(usize),
    /// Wrapped line `part` of comparison row `row`.
    Text { row: usize, part: usize },
}

#[derive(Default)]
struct View {
    lines: Vec<Line>,
    /// Index into `lines` where each block of consecutive changes starts.
    changes: Vec<usize>,
    columns: usize,
    only_changes: bool,
}

pub struct App {
    files: [Option<PathBuf>; 2],
    state: State,
    update: Update,
    only_changes: bool,
    view: Option<View>,
    current_change: Option<usize>,
    scroll_to: Option<usize>,
    /// Comparison row at the top of the list, to keep the place across rebuilds.
    top_row: usize,
    /// Lines currently on screen.
    on_screen: std::ops::Range<usize>,
    /// Set to stop the comparison that is running.
    cancel: Arc<AtomicBool>,
    notice: Option<String>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Vec<PathBuf>) -> Self {
        load_system_fonts(&cc.egui_ctx);
        let mut app = Self {
            files: [None, None],
            state: State::Waiting,
            update: check_for_update(&cc.egui_ctx),
            only_changes: false,
            view: None,
            current_change: None,
            scroll_to: None,
            top_row: 0,
            on_screen: 0..0,
            cancel: Arc::default(),
            notice: None,
        };
        for (slot, path) in initial.into_iter().enumerate().take(2) {
            app.files[slot] = Some(path);
        }
        app.compare(&cc.egui_ctx);
        app
    }

    /// Starts comparing in the background once both files are chosen.
    fn compare(&mut self, ctx: &egui::Context) {
        self.view = None;
        self.current_change = None;
        // New results start at the top, not where the previous ones were left.
        self.scroll_to = Some(0);
        self.top_row = 0;
        self.notice = None;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        let [Some(old), Some(new)] = self.files.clone() else {
            self.state = State::Waiting;
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let cancel = Arc::clone(&self.cancel);
        std::thread::spawn(move || {
            // The receiver is dropped when the user picks other files meanwhile.
            let _ = sender.send(run_comparison(&old, &new, &cancel));
            ctx.request_repaint();
        });
        // Replacing the previous receiver discards any stale result.
        self.state = State::Working(receiver);
    }

    fn poll(&mut self) {
        if let State::Working(receiver) = &self.state {
            match receiver.try_recv() {
                Ok(Ok(outcome)) => self.state = State::Done(outcome),
                Ok(Err(message)) => self.state = State::Failed(message),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.state = State::Failed("Karşılaştırma beklenmedik şekilde durdu.".into());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Update::Checking(receiver) = &self.update {
            match receiver.try_recv() {
                Ok(status) => self.update = Update::Done(status),
                Err(mpsc::TryRecvError::Disconnected) => {
                    let message = "Güncelleme denetlenemedi.".to_string();
                    self.update = Update::Done(UpdateStatus::Failed(message));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let mut dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        match dropped.len() {
            0 => return,
            // One file fills the first empty box, otherwise replaces the new one.
            1 => {
                let slot = usize::from(self.files[0].is_some());
                self.files[slot] = dropped.pop();
            }
            // Two files: the one modified earlier is taken as the old one.
            _ => {
                dropped.truncate(2);
                dropped.sort_by_key(|p| modified(p));
                let mut dropped = dropped.into_iter();
                self.files = [dropped.next(), dropped.next()];
            }
        }
        self.compare(ctx);
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Ne Değişti");
            ui.label(RichText::new(format!("sürüm {VERSION}")).weak());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let checking = matches!(self.update, Update::Checking(_));
                let button = egui::Button::new("Güncellemeleri denetle");
                if ui.add_enabled(!checking, button).clicked() {
                    self.update = check_for_update(ui.ctx());
                }
                match &self.update {
                    Update::Checking(_) => {
                        ui.label("Denetleniyor…");
                        ui.spinner();
                    }
                    Update::Done(UpdateStatus::UpToDate) => {
                        ui.label("Uygulama güncel.");
                    }
                    Update::Done(UpdateStatus::NoRelease) => {
                        ui.label("Yayınlanmış sürüm bulunamadı.");
                    }
                    Update::Done(UpdateStatus::NotConfigured) => {
                        ui.label(RichText::new("Güncelleme adresi ayarlanmamış.").weak());
                    }
                    Update::Done(UpdateStatus::Failed(message)) => {
                        ui.label(message.as_str());
                    }
                    Update::Done(UpdateStatus::Available { version, url }) => {
                        if ui.button("İndirme sayfasını aç").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        }
                        ui.label(RichText::new(format!("Yeni sürüm var: {version}")).strong());
                    }
                }
            });
        });
    }

    fn file_boxes(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 130.0) / 2.0;
            for (slot, title) in ["Eski PDF", "Yeni PDF"].into_iter().enumerate() {
                if slot == 1 && ui.button("↔ Yer değiştir").clicked() {
                    self.files.swap(0, 1);
                    changed = true;
                }
                ui.group(|ui| {
                    ui.set_width(width - 20.0);
                    ui.horizontal(|ui| {
                        ui.strong(title);
                        if ui.button("Seç…").clicked() {
                            let dialog = rfd::FileDialog::new()
                                .set_title(title)
                                .add_filter("PDF", &["pdf"]);
                            if let Some(path) = dialog.pick_file() {
                                self.files[slot] = Some(path);
                                changed = true;
                            }
                        }
                        match &self.files[slot] {
                            Some(path) => {
                                ui.add(egui::Label::new(file_name(path)).truncate())
                                    .on_hover_text(path.display().to_string());
                            }
                            None => {
                                ui.label(RichText::new("ya da buraya sürükleyin").weak());
                            }
                        }
                    });
                });
            }
        });
        if changed {
            self.compare(ui.ctx());
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let State::Done(outcome) = &self.state else {
            return;
        };
        let stats = outcome.comparison.stats;
        let seconds = outcome.seconds;
        let block_count = self.view.as_ref().map_or(0, |v| v.changes.len());
        let mut step: i32 = 0;
        let mut save = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "~ {} değişen   + {} eklenen   − {} silinen",
                stats.changed, stats.added, stats.removed
            ));
            ui.label(RichText::new(format!("({seconds:.2} sn)")).weak());
            ui.separator();
            ui.checkbox(&mut self.only_changes, "Yalnızca değişiklikler");
            ui.separator();
            ui.add_enabled_ui(block_count > 0, |ui| {
                if ui.button("↑ Önceki").on_hover_text("Shift+F3").clicked() {
                    step = -1;
                }
                if ui.button("↓ Sonraki").on_hover_text("F3").clicked() {
                    step = 1;
                }
                if let Some(current) = self.current_change {
                    ui.label(format!("{} / {block_count}", current + 1));
                }
            });
            ui.separator();
            save = ui.button("Raporu kaydet…").clicked();
        });
        for warning in &outcome.warnings {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
        if let Some(notice) = &self.notice {
            ui.label(notice.as_str());
        }

        ui.input(|i| {
            if i.key_pressed(Key::F3) {
                step = if i.modifiers.shift { -1 } else { 1 };
            }
        });
        if let Some(view) = &self.view
            && step != 0
            && block_count > 0
        {
            let next = next_change(
                &view.changes,
                self.current_change,
                &self.on_screen,
                step > 0,
            );
            self.current_change = Some(next);
            self.scroll_to = Some(view.changes[next]);
        }
        if save {
            self.save_report();
        }
    }

    fn save_report(&mut self) {
        let (State::Done(outcome), [Some(old), Some(new)]) = (&self.state, &self.files) else {
            return;
        };
        let dialog = rfd::FileDialog::new()
            .set_file_name("ne-degisti-raporu.txt")
            .add_filter("Metin", &["txt"]);
        let Some(path) = dialog.save_file() else {
            return;
        };
        let text = report::to_text(
            &outcome.comparison,
            &file_name(old),
            &file_name(new),
            &outcome.warnings,
        );
        self.notice = Some(match std::fs::write(&path, text) {
            Ok(()) => format!("Rapor kaydedildi: {}", path.display()),
            Err(error) => format!("Rapor kaydedilemedi: {error}"),
        });
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        let outcome = match &self.state {
            State::Waiting => {
                return center(ui, "İki PDF'i pencereye sürükleyin ya da yukarıdan seçin.");
            }
            State::Working(_) => {
                ui.centered_and_justified(|ui| ui.spinner());
                return;
            }
            State::Failed(message) => {
                return center(ui, message);
            }
            State::Done(outcome) => outcome,
        };

        let font = FontId::monospace(FONT_SIZE);
        let (char_width, row_height) =
            ui.fonts_mut(|f| (f.glyph_width(&font, 'm'), f.row_height(&font).ceil() + 3.0));
        let scrollbar = ui.spacing().scroll.bar_width + ui.spacing().scroll.bar_inner_margin;
        let column = ((ui.available_width() - GUTTER - scrollbar) / 2.0).max(100.0);
        let columns = (((column - 2.0 * PADDING) / char_width).floor() as usize).max(10);

        let stale = self
            .view
            .as_ref()
            .is_none_or(|v| v.columns != columns || v.only_changes != self.only_changes);
        if stale {
            let view = build_view(&outcome.comparison, columns, self.only_changes);
            // Same results, new shape: stay on the row that was at the top.
            if self.view.is_some() {
                let row = self.top_row;
                let line = view
                    .lines
                    .iter()
                    .position(|l| matches!(l, Line::Text { row: r, .. } if *r >= row));
                // Past the last shown row, stay at the end rather than jump to the top.
                let last = view.lines.len().saturating_sub(1);
                self.scroll_to = Some(line.unwrap_or(last) + 2);
            }
            self.view = Some(view);
            // The toolbar was drawn without the change count; draw again.
            ui.ctx().request_repaint();
        }
        let Some(view) = &self.view else {
            return;
        };

        if view.lines.is_empty() {
            let message = if outcome.warnings.is_empty() {
                "Fark bulunamadı: iki belgenin metni aynı."
            } else {
                "Okunabilen metinde fark yok; yukarıdaki uyarılara bakın."
            };
            return center(ui, message);
        }

        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical().auto_shrink(false);
        if let Some(line) = self.scroll_to.take() {
            area = area.vertical_scroll_offset(line.saturating_sub(2) as f32 * row_height);
        }
        let mut on_screen = 0..0;
        let mut top_row = self.top_row;
        area.show_rows(ui, row_height, view.lines.len(), |ui, range| {
            on_screen = range.clone();
            let first = view.lines[range.clone()].iter().find_map(|l| match l {
                Line::Text { row, .. } => Some(*row),
                Line::Gap(_) => None,
            });
            top_row = first.unwrap_or(top_row);
            for line in &view.lines[range] {
                let size = vec2(ui.available_width(), row_height);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                draw_line(ui, rect, column, &outcome.comparison, line, columns);
                if let Line::Text { row, .. } = line {
                    let row = &outcome.comparison.rows[*row];
                    response.context_menu(|ui| {
                        for (label, cell) in [
                            ("Eski satırı kopyala", &row.old),
                            ("Yeni satırı kopyala", &row.new),
                        ] {
                            let Some(cell) = cell else {
                                continue;
                            };
                            if ui.button(label).clicked() {
                                ui.ctx().copy_text(cell.text());
                                ui.close();
                            }
                        }
                    });
                }
            }
        });
        self.on_screen = on_screen;
        self.top_row = top_row;
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.take_dropped_files(ui.ctx());
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(6.0);
            self.header(ui);
            ui.add_space(6.0);
            self.file_boxes(ui);
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show(ui, |ui| self.results(ui));
    }
}

fn center(ui: &mut egui::Ui, text: &str) {
    ui.centered_and_justified(|ui| ui.label(RichText::new(text).size(16.0)));
}

fn check_for_update(ctx: &egui::Context) -> Update {
    let (sender, receiver) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        // The receiver only disappears when the app is closing.
        let _ = sender.send(update::check(REPOSITORY, VERSION));
        ctx.request_repaint();
    });
    Update::Checking(receiver)
}

/// Reads both files at the same time, then diffs them.
fn run_comparison(old: &Path, new: &Path, cancel: &AtomicBool) -> Result<Outcome, String> {
    let started = Instant::now();
    let (old_doc, new_doc) = std::thread::scope(|scope| {
        let other = scope.spawn(|| extract::extract_isolated(old, cancel));
        let new_doc = extract::extract_isolated(new, cancel);
        (other.join().unwrap_or(Err(ExtractError::Broken)), new_doc)
    });
    let fail =
        |path: &Path, error: ExtractError| format!("{}: {}", file_name(path), error.message());
    let old_doc = old_doc.map_err(|e| fail(old, e))?;
    let new_doc = new_doc.map_err(|e| fail(new, e))?;

    let mut warnings = Vec::new();
    for (path, doc) in [(old, &old_doc), (new, &new_doc)] {
        let name = file_name(path);
        let blank: Vec<usize> = doc
            .pages
            .iter()
            .enumerate()
            .filter(|(i, text)| text.trim().is_empty() && !doc.failed_pages.contains(&(i + 1)))
            .map(|(i, _)| i + 1)
            .collect();
        for (pages, problem) in [
            (&doc.failed_pages, "okunamadı ve boş sayıldı"),
            (
                &doc.garbled_pages,
                "içinde çözülemeyen harf var; fark gözden kaçabilir",
            ),
            (
                &blank,
                "içinde yazı yok (resim olabilir); resimler karşılaştırılmaz",
            ),
        ] {
            if !pages.is_empty() {
                let list: Vec<String> = pages.iter().take(20).map(ToString::to_string).collect();
                let list = list.join(", ");
                warnings.push(format!(
                    "⚠ {name}: {} sayfa {problem} (sayfa {list}).",
                    pages.len()
                ));
            }
        }
        if doc.pages.iter().all(|p| p.trim().is_empty()) {
            return Err(format!(
                "{name}: içinde okunabilir yazı yok. Taranmış (resim) PDF'ler karşılaştırılamaz."
            ));
        }
    }
    let comparison = diff::compare_until(&old_doc.pages, &new_doc.pages, cancel);
    if comparison.coarse {
        warnings.push(
            "⚠ Belgeler çok farklı olduğu için bazı değişiklikler 'silinen + eklenen' olarak gösteriliyor."
                .to_string(),
        );
    }
    Ok(Outcome {
        comparison,
        warnings,
        seconds: started.elapsed().as_secs_f32(),
    })
}

fn wrapped_parts(cell: Option<&Cell>, columns: usize) -> usize {
    cell.map_or(1, |c| {
        // Most lines fit; bytes are never fewer than characters.
        if c.segments.iter().map(|s| s.text.len()).sum::<usize>() <= columns {
            1
        } else {
            wrap(&c.segments, columns).len()
        }
    })
}

fn build_view(comparison: &Comparison, columns: usize, only_changes: bool) -> View {
    let rows = &comparison.rows;
    let mut visible = vec![!only_changes; rows.len()];
    if only_changes {
        for (index, row) in rows.iter().enumerate() {
            if row.kind != Kind::Same {
                let end = (index + CONTEXT + 1).min(rows.len());
                visible[index.saturating_sub(CONTEXT)..end].fill(true);
            }
        }
    }

    let mut view = View {
        columns,
        only_changes,
        ..Default::default()
    };
    // With no differences at all the filtered view stays empty.
    if only_changes && !visible.contains(&true) {
        return view;
    }
    let mut hidden = 0;
    let mut in_change = false;
    for (index, row) in rows.iter().enumerate() {
        if !visible[index] {
            hidden += 1;
            in_change = false;
            continue;
        }
        if hidden > 0 {
            view.lines.push(Line::Gap(hidden));
            hidden = 0;
        }
        let changed = row.kind != Kind::Same;
        if changed && !in_change {
            view.changes.push(view.lines.len());
        }
        in_change = changed;
        let parts =
            wrapped_parts(row.old.as_ref(), columns).max(wrapped_parts(row.new.as_ref(), columns));
        view.lines
            .extend((0..parts).map(|part| Line::Text { row: index, part }));
    }
    if hidden > 0 {
        view.lines.push(Line::Gap(hidden));
    }
    view
}

/// The change to jump to: the neighbour of the current one while it is still on
/// screen, otherwise the nearest one from where the user has scrolled to.
fn next_change(
    changes: &[usize],
    current: Option<usize>,
    on_screen: &std::ops::Range<usize>,
    forward: bool,
) -> usize {
    let count = changes.len();
    match current.filter(|&c| c < count && on_screen.contains(&changes[c])) {
        Some(c) if forward => (c + 1) % count,
        Some(c) => (c + count - 1) % count,
        None if forward => {
            let found = changes.iter().position(|&line| line >= on_screen.start);
            found.unwrap_or(0)
        }
        None => {
            let found = changes.iter().rposition(|&line| line < on_screen.start);
            found.unwrap_or(count - 1)
        }
    }
}

struct Palette {
    removed: Color32,
    removed_strong: Color32,
    added: Color32,
    added_strong: Color32,
    empty: Color32,
}

fn palette(dark: bool) -> Palette {
    let rgb = Color32::from_rgb;
    if dark {
        Palette {
            removed: rgb(70, 30, 34),
            removed_strong: rgb(140, 45, 52),
            added: rgb(24, 58, 38),
            added_strong: rgb(36, 112, 66),
            empty: rgb(38, 38, 40),
        }
    } else {
        Palette {
            removed: rgb(255, 230, 230),
            removed_strong: rgb(255, 176, 176),
            added: rgb(226, 248, 230),
            added_strong: rgb(160, 228, 176),
            empty: rgb(236, 236, 238),
        }
    }
}

fn draw_line(
    ui: &egui::Ui,
    rect: Rect,
    column: f32,
    comparison: &Comparison,
    line: &Line,
    columns: usize,
) {
    let painter = ui.painter();
    let font = FontId::monospace(FONT_SIZE);
    let weak = ui.visuals().weak_text_color();
    let (row, part) = match *line {
        Line::Gap(count) => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("··· {count} değişmeyen satır ···"),
                font,
                weak,
            );
            return;
        }
        Line::Text { row, part } => (&comparison.rows[row], part),
    };
    let colors = palette(ui.visuals().dark_mode);
    // A sign as well as a colour, so the meaning does not depend on colour alone.
    let sign = match row.kind {
        Kind::Same => " ",
        Kind::Added => "+",
        Kind::Removed => "−",
        Kind::Changed => "~",
    };
    if part == 0 {
        let page = row.new.as_ref().or(row.old.as_ref()).map_or(0, |c| c.page);
        painter.text(
            pos2(rect.left() + 2.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{sign} s.{page}"),
            font.clone(),
            weak,
        );
    }
    let sides = [
        (&row.old, colors.removed, colors.removed_strong),
        (&row.new, colors.added, colors.added_strong),
    ];
    for (side, (cell, soft, strong)) in sides.into_iter().enumerate() {
        let left = rect.left() + GUTTER + side as f32 * column;
        let area = Rect::from_min_size(pos2(left, rect.top()), vec2(column - 2.0, rect.height()));
        let Some(cell) = cell else {
            painter.rect_filled(area, 0.0, colors.empty);
            continue;
        };
        if row.kind != Kind::Same {
            painter.rect_filled(area, 0.0, soft);
        }
        let lines = wrap(&cell.segments, columns);
        let Some(segments) = lines.get(part) else {
            continue;
        };
        let mut job = LayoutJob::default();
        for segment in segments {
            let format = TextFormat {
                font_id: font.clone(),
                color: if row.kind == Kind::Same {
                    ui.visuals().text_color()
                } else {
                    ui.visuals().strong_text_color()
                },
                background: if segment.changed {
                    strong
                } else {
                    Color32::TRANSPARENT
                },
                ..Default::default()
            };
            job.append(&segment.text, 0.0, format);
        }
        let galley = painter.layout_job(job);
        let top = rect.center().y - galley.size().y / 2.0;
        painter
            .with_clip_rect(area.intersect(ui.clip_rect()))
            .galley(pos2(left + PADDING, top), galley, ui.visuals().text_color());
    }
}

/// Prefers the Windows fonts; the built-in ones remain as fallback.
fn load_system_fonts(ctx: &egui::Context) {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let directory = Path::new(&windows).join("Fonts");
    let mut fonts = FontDefinitions::default();
    for (file, family) in [
        ("segoeui.ttf", FontFamily::Proportional),
        ("consola.ttf", FontFamily::Monospace),
    ] {
        if let Ok(bytes) = std::fs::read(directory.join(file)) {
            fonts
                .font_data
                .insert(file.into(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, file.into());
        }
    }
    ctx.set_fonts(fonts);
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::next_change;

    #[test]
    fn steps_through_changes_and_wraps_around() {
        let changes = [2, 10, 500];
        assert_eq!(next_change(&changes, Some(0), &(0..20), true), 1);
        assert_eq!(next_change(&changes, Some(0), &(0..20), false), 2);
    }

    #[test]
    fn after_scrolling_away_it_continues_from_what_is_visible() {
        let changes = [2, 10, 500, 900];
        assert_eq!(next_change(&changes, Some(0), &(400..430), true), 2);
        assert_eq!(next_change(&changes, None, &(400..430), false), 1);
    }
}
