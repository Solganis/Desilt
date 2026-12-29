//! The files of the chosen rule: at once as the scan holds them, largest first once put in order.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::text::format_size;
use desilt_core::scan::{FoundDirectory, FoundFile, RuleScan};
use eframe::egui::{self, Align, Layout, RichText, Sense, Stroke, TextStyle, Ui, Vec2};
use egui_extras::{Column, TableBuilder};

use crate::draw::spinner;
use crate::job::{Job, Poll};
use crate::label::{Widths, fitted};
use crate::text::MIDDLE;
use crate::theme::Palette;
use crate::widgets::{
    EDGE, TABLE_TICK_WIDTH, Ticked, Title, column_title, table_tick_box, to_the_right,
};

const HEADER_HEIGHT: f32 = 28.0;
const ROW_HEIGHT: f32 = 24.0;
const SIZE_WIDTH: f32 = 68.0;
/// Between a size and its path.
const GAP: f32 = 20.0;

#[derive(Debug)]
enum Order {
    /// Directory by directory, as the scan holds them.
    Stored,
    Sorting(Job<Box<[usize]>>),
    LargestFirst(Box<[usize]>),
}

#[derive(Debug)]
pub enum Action {
    Toggle(PathBuf),
    Exclude(PathBuf),
    Open(PathBuf),
    IgnoreRule(String),
}

#[derive(Debug)]
pub struct Chosen {
    rule: usize,
    query: String,
    scan: Arc<RuleScan>,
    order: Order,
    pending_search: Option<egui::Context>,
    folder: Option<PathBuf>,
}

impl Chosen {
    /// Orders the files on a thread of its own: 2.5 million were in order 46 ms after asking.
    pub fn new(rule: usize, scan: Arc<RuleScan>, context: egui::Context) -> Self {
        let sorted = Arc::clone(&scan);
        Self::ordered_by(rule, scan, context, move || sorted.largest_first())
    }

    pub(crate) fn ordered_by(
        rule: usize,
        scan: Arc<RuleScan>,
        context: egui::Context,
        order: impl FnOnce() -> Box<[usize]> + Send + 'static,
    ) -> Self {
        Self {
            rule,
            query: String::new(),
            folder: folder_of(scan.directories()),
            scan,
            order: Order::Sorting(Job::start(context, order)),
            pending_search: None,
        }
    }

    pub fn rule(&self) -> usize {
        self.rule
    }

    /// The folder that holds every file of the rule, when it is more than the root of a drive.
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn rows(&self) -> usize {
        match &self.order {
            Order::LargestFirst(order) => order.len(),
            _ if !self.query.is_empty() => 0,
            _ => self.scan.len(),
        }
    }

    pub fn search(&mut self, ui: &mut Ui) {
        let query = &mut self.query;
        let field =
            crate::widgets::search(ui, egui::Id::unique("file search"), query, "Find a file");
        if field.changed() {
            self.refilter(ui.ctx().clone());
        }
    }

    fn refilter(&mut self, context: egui::Context) {
        if self.is_sorting() {
            // Keep one worker and only the latest query while the previous sort finishes.
            self.pending_search = Some(context);
        } else {
            let scan = Arc::clone(&self.scan);
            let query = self.query.clone();
            self.order = Order::Sorting(Job::start(context, move || scan.matching(&query)));
        }
    }

    pub fn is_sorting(&self) -> bool {
        matches!(self.order, Order::Sorting(_))
    }

    pub fn is_largest_first(&self) -> bool {
        matches!(self.order, Order::LargestFirst(_))
    }

    /// A worker that died leaves the files as the scan holds them.
    pub fn poll(&mut self) {
        let Order::Sorting(job) = &self.order else {
            return;
        };
        self.order = match job.poll() {
            Poll::Running => return,
            Poll::Done(order) => Order::LargestFirst(order),
            Poll::Died => Order::Stored,
        };
        if let Some(context) = self.pending_search.take() {
            self.refilter(context);
        }
    }

    fn file(&self, row: usize) -> Option<FoundFile<'_>> {
        let place = match &self.order {
            Order::LargestFirst(order) => *order.get(row)?,
            Order::Stored | Order::Sorting(_) => row,
        };
        self.scan.file(place)
    }

    /// The path of a file from the folder of the rule, or whole without one.
    fn place_of(&self, file: FoundFile<'_>) -> PathBuf {
        let folder = self.folder.as_deref();
        let within = folder.and_then(|folder| file.directory.strip_prefix(folder).ok());
        within.unwrap_or(file.directory).join(file.name)
    }

    /// `top_row` is a row to bring to the top of the table.
    pub fn show(
        &self,
        ui: &mut Ui,
        top_row: Option<usize>,
        selected: impl Fn(FoundFile<'_>) -> bool,
    ) -> Option<Action> {
        let mut action = None;
        let palette = Palette::of(ui.ctx().theme());
        let across = ui.max_rect().x_range();
        let line = Stroke::new(1.0, palette.line);
        ui.painter().hline(across, ui.cursor().top(), line);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        // Asked letter by letter the widths of 27 paths took 0.2 ms of each frame.
        let small = Widths::of(ui, TextStyle::Small.resolve(ui.style()));
        let mut table = TableBuilder::new(ui)
            .id_salt("files")
            .animate_scrolling(false)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(TABLE_TICK_WIDTH))
            .column(Column::exact(SIZE_WIDTH))
            .column(Column::remainder().clip(true));
        if let Some(row) = top_row {
            table = table.scroll_to_row(row, Some(Align::TOP));
        }
        let size_title = if self.is_largest_first() {
            Title::Ordered
        } else {
            Title::Plain
        };
        let table = table.header(HEADER_HEIGHT, |mut header| {
            header.col(|_| {});
            header.col(|ui| {
                to_the_right(ui, 0.0, |ui| column_title(ui, "Size", size_title));
            });
            header.col(|ui| {
                ui.add_space(GAP);
                column_title(ui, "Path", Title::Plain);
                if self.is_sorting() {
                    to_the_right(ui, EDGE, |ui| {
                        let sorting = RichText::new(crate::locale::tr("Sorting by size")).small();
                        ui.label(sorting.color(palette.text_muted));
                        ui.add_space(6.0);
                        spinner(ui, 12.0);
                    });
                }
            });
        });
        table.body(|body| {
            body.rows(ROW_HEIGHT, self.rows(), |mut row| {
                let number = row.index() + 1;
                let Some(file) = self.file(row.index()) else {
                    return;
                };
                row.col(|ui| {
                    let checked = selected(file);
                    let tick = if checked { Ticked::Yes } else { Ticked::No };
                    let label = crate::locale::message("Select file {}", &[&number]);
                    if table_tick_box(ui, ROW_HEIGHT, tick, &label).clicked() {
                        action = Some(Action::Toggle(file.path()));
                    }
                });
                let size = format_size(file.size);
                let path = self.place_of(file).display().to_string();
                row.col(|ui| {
                    to_the_right(ui, 0.0, |ui| ui.label(RichText::new(size).small()));
                });
                row.col(|ui| {
                    ui.add_space(GAP);
                    let room = Vec2::new(ui.available_width() - EDGE, ROW_HEIGHT);
                    let ink = palette.text_muted;
                    ui.allocate_ui_with_layout(room, *ui.layout(), |ui| {
                        let item = fitted(ui, &path, &small, ink, MIDDLE, Sense::click());
                        item.context_menu(|ui| {
                            if ui.button(crate::locale::tr("Open folder")).clicked() {
                                action = Some(Action::Open(file.directory.into()));
                                ui.close();
                            }
                            if ui
                                .button(crate::locale::tr("Always exclude file"))
                                .clicked()
                            {
                                action = Some(Action::Exclude(file.path()));
                                ui.close();
                            }
                            if ui
                                .button(crate::locale::tr("Always exclude folder"))
                                .clicked()
                            {
                                action = Some(Action::Exclude(file.directory.into()));
                                ui.close();
                            }
                        });
                    });
                });
            });
        });
        action
    }
}

/// The deepest folder that holds every directory, when it is more than the root of a drive.
fn folder_of(directories: &[FoundDirectory]) -> Option<PathBuf> {
    // Compared by bytes: by components 200,000 directories took 45 ms.
    fn spelled(directory: &FoundDirectory) -> &[u8] {
        directory.path().as_os_str().as_encoded_bytes()
    }
    let first = directories.first()?;
    let mut shared = spelled(first);
    for directory in directories {
        let spelling = spelled(directory);
        if !spelling.starts_with(shared) {
            let same = shared
                .iter()
                .zip(spelling)
                .take_while(|(left, right)| left == right);
            shared = &shared[..same.count()];
        }
    }
    let is_separator = |byte: &u8| std::path::is_separator(char::from(*byte));
    let ends_a_name = |directory| {
        spelled(directory)
            .get(shared.len())
            .is_none_or(is_separator)
    };
    let length = if directories.iter().all(ends_a_name) {
        shared.len()
    } else {
        shared.iter().rposition(is_separator)?
    };
    let mut ancestors = first.path().ancestors();
    let folder = ancestors.find(|ancestor| ancestor.as_os_str().len() == length)?;
    let is_deep = folder
        .components()
        .any(|part| matches!(part, Component::Normal(_)));
    is_deep.then(|| folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use eframe::egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;
    use crate::testing::{painted, painted_whole, run_until, shown, themed};

    fn three_files() -> Arc<RuleScan> {
        let files = [("a.tmp", 1), ("b.tmp", 900), ("c.tmp", 50)];
        let cache = FoundDirectory::new(Path::new(r"C:\Cache"), files).unwrap();
        Arc::new(RuleScan::new(vec![cache], Vec::new()))
    }

    #[test]
    fn typing_while_sorting_keeps_only_the_latest_search() {
        let (release, wait) = mpsc::channel::<()>();
        let context = egui::Context::default();
        let mut chosen = Chosen::ordered_by(0, three_files(), context.clone(), move || {
            wait.recv().unwrap();
            Box::new([0, 1, 2])
        });
        for query in ["a", "b", "C.TMP"] {
            chosen.query = query.to_owned();
            chosen.refilter(context.clone());
            chosen.poll();
            assert_eq!(chosen.rows(), 0);
            assert!(chosen.pending_search.is_some());
        }
        release.send(()).unwrap();
        let mut view = table(chosen);
        run_until(&mut view, |chosen| !chosen.is_sorting());
        assert_eq!(view.state().rows(), 1);
        assert_eq!(view.state().file(0).unwrap().name, "c.tmp");
    }

    #[test]
    fn stale_order_index_exposes_no_file_actions() {
        let chosen = Chosen::ordered_by(0, three_files(), egui::Context::default(), || {
            Box::new([usize::MAX])
        });
        let mut harness = table(chosen);
        run_until(&mut harness, |chosen| !chosen.is_sorting());
        assert!(harness.query_by_label("Select file 1").is_none());
    }

    fn table(chosen: Chosen) -> Harness<'static, Chosen> {
        let show = |ui: &mut Ui, chosen: &mut Chosen| {
            chosen.poll();
            chosen.show(ui, None, |_| false);
        };
        Harness::new_ui_state(themed(show), chosen)
    }

    /// The files and a row to bring to the top of their table.
    type Scrolled = (Chosen, Option<usize>);

    /// The numbers of the rows named `row N` on the screen with `top_row` brought to the top.
    fn numbers_at(harness: &mut Harness<'_, Scrolled>, top_row: Option<usize>) -> Vec<u64> {
        harness.state_mut().1 = top_row;
        harness.run_steps(2);
        numbers(harness)
    }

    /// The numbers of the rows named `row N` of which the last frame painted the whole name.
    fn numbers(harness: &Harness<'_, Scrolled>) -> Vec<u64> {
        let rows = painted_whole(harness).into_iter();
        let rows = rows.filter_map(|row| row.strip_prefix("row ")?.parse().ok());
        rows.collect()
    }

    #[test]
    fn files_are_shown_as_the_scan_holds_them_until_they_are_put_largest_first() {
        let (release, released) = mpsc::channel::<()>();
        let scan = three_files();
        let sorted = Arc::clone(&scan);
        let order = move || {
            released.recv().unwrap();
            sorted.largest_first()
        };
        let chosen = Chosen::ordered_by(4, scan, egui::Context::default(), order);
        let mut harness = table(chosen);

        harness.run_steps(3);
        let while_sorting = shown(&harness, ".tmp");
        let was_sorting = harness.query_by_label("Sorting by size").is_some();
        let title_while_sorting = harness.get_by_label("Size").rect().width();
        release.send(()).unwrap();
        run_until(&mut harness, |chosen| !chosen.is_sorting());

        let stored = ["a.tmp", "b.tmp", "c.tmp"];
        assert_eq!(
            (while_sorting, was_sorting),
            (stored.map(str::to_owned).to_vec(), true)
        );
        let largest_first = ["b.tmp", "c.tmp", "a.tmp"];
        assert_eq!(shown(&harness, ".tmp"), largest_first);
        assert!(harness.query_by_label("Sorting by size").is_none());
        let (size, path) = (
            harness.get_by_label("Size").rect(),
            harness.get_by_label("Path").rect(),
        );
        let largest = harness.get_by_label("900 B").rect();
        let next = harness.get_by_label("50 B").rect();
        let its_path = harness.get_by_label("b.tmp").rect();
        assert_eq!(size.width() - title_while_sorting, 14.0);
        assert_eq!(next.center().y - largest.center().y, 24.0);
        assert!(
            (its_path.left() - largest.right() - 20.0).abs() < 0.5,
            "{its_path:?}"
        );
        assert!(
            (size.right() - largest.right()).abs() < 0.5,
            "{size:?} {largest:?}"
        );
        assert!((path.left() - size.right() - GAP).abs() < 0.5, "{path:?}");
        assert_eq!(largest.center().y - size.center().y, 26.0);
        assert_eq!((harness.state().rule(), harness.state().rows()), (4, 3));
        assert_eq!(harness.state().folder(), Some(Path::new(r"C:\Cache")));
    }

    fn scrolled_files(rows: u64) -> Harness<'static, Scrolled> {
        let files = (1..=rows).map(|row| (format!("row {row:07}"), rows - row));
        let directory = FoundDirectory::new(Path::new(""), files).unwrap();
        let scan = Arc::new(RuleScan::new(vec![directory], Vec::new()));
        let chosen = Chosen::new(0, scan, egui::Context::default());
        let show = |ui: &mut Ui, (chosen, top_row): &mut Scrolled| {
            chosen.poll();
            chosen.show(ui, *top_row, |_| false);
        };
        let mut view = Harness::new_ui_state(themed(show), (chosen, None));
        run_until(&mut view, |(chosen, _)| !chosen.is_sorting());
        view
    }

    #[test]
    fn a_long_file_list_has_a_grabbable_scrollbar_and_reaches_the_last_file() {
        let mut view = scrolled_files(512);
        view.run();
        let bar = view.get_by_role(Role::ScrollBar).rect();
        let ink = Palette::of(view.ctx.theme()).text_muted;
        let thumb = crate::testing::filled(&view, ink)
            .into_iter()
            .find(|rect| bar.contains(rect.center()) && rect.height() >= 43.0)
            .unwrap();
        assert!((thumb.width() - 9.0).abs() <= 0.5, "{thumb:?}");
        assert!((bar.width() - 12.0).abs() <= 0.5, "{bar:?}");
        let end = numbers_at(&mut view, Some(511));
        assert_eq!(end.last(), Some(&512));
    }

    #[test]
    fn file_scrollbar_expands_in_place_and_drags_from_its_inner_edge() {
        let mut view = scrolled_files(512);
        view.run();
        let bar = view.get_by_role(Role::ScrollBar).rect();
        let first = view.get_by_label("row 0000001").rect();
        let start = egui::pos2(bar.left() + 1.0, bar.top() + 22.0);
        view.hover_at(start);
        view.run_steps(20);
        let ink = Palette::of(view.ctx.theme()).text;
        let expanded = crate::testing::filled(&view, ink);
        assert!(
            expanded.iter().any(|rect| rect.contains(start)
                && (rect.width() - 12.0).abs() <= 0.5
                && rect.height() >= 43.0),
            "{expanded:?}"
        );
        assert_eq!(view.get_by_label("row 0000001").rect(), first);
        view.drag_at(start);
        view.step();
        let end = egui::pos2(start.x, bar.bottom() - 1.0);
        view.hover_at(end);
        view.run_steps(3);
        view.drop_at(end);
        view.run_steps(20);
        assert_eq!(numbers(&view).last(), Some(&512));
        let idle = crate::testing::filled(&view, Palette::of(view.ctx.theme()).text_muted);
        assert!(
            idle.iter().any(
                |rect| rect.contains(bar.center_bottom() - egui::vec2(0.0, 2.0))
                    && (rect.width() - 9.0).abs() <= 0.5
            ),
            "{idle:?}"
        );
    }

    #[test]
    fn table_of_millions_of_rows_shows_its_last_rows_when_it_is_at_its_end() {
        let rows: u64 = 2_500_000;
        let mut harness = scrolled_files(rows);
        let at_the_top = numbers_at(&mut harness, None);
        let in_the_middle = numbers_at(&mut harness, Some(1_250_000));
        let at_the_end = numbers_at(&mut harness, Some(2_499_999));

        let back_in_the_middle = numbers_at(&mut harness, Some(1_250_000));
        let back_at_the_top = numbers_at(&mut harness, Some(0));

        assert_eq!(at_the_top[..3], [1, 2, 3]);
        assert!(in_the_middle.len() > 10, "{in_the_middle:?}");
        let middle = 1_250_000..1_250_100;
        assert!(
            in_the_middle.iter().all(|row| middle.contains(row)),
            "{in_the_middle:?}"
        );
        assert!(in_the_middle.contains(&1_250_001), "{in_the_middle:?}");
        assert_eq!(at_the_end.last(), Some(&rows));
        assert_eq!(back_in_the_middle, in_the_middle);
        assert_eq!(back_at_the_top[..3], [1, 2, 3]);
        harness.state_mut().1 = Some(500_000);
        harness.step();
        harness.state_mut().1 = Some(2_000_000);
        harness.step();
        let a_frame_after_the_first = numbers(&harness);
        let first_row = harness.get_by_label("row 0500001").rect();
        harness.step();
        let a_frame_after_the_second = numbers(&harness);
        assert_eq!(
            a_frame_after_the_first[0], 500_001,
            "{a_frame_after_the_first:?}"
        );
        assert_eq!(
            a_frame_after_the_second[0], 2_000_001,
            "{a_frame_after_the_second:?}"
        );
        let under_the_header = 8.0 + HEADER_HEIGHT + ROW_HEIGHT / 2.0;
        assert!(
            (first_row.center().y - under_the_header).abs() <= 2.0,
            "{first_row:?}"
        );
    }

    #[test]
    fn path_too_long_for_its_column_loses_its_middle_and_is_told_whole_under_the_pointer() {
        let deep = r"AppData\Local\Microsoft\Edge\User Data\Default\Service Worker";
        let long = format!(r"{deep}\CacheStorage\9e3817\9e3817e878de84fb\index-dir");
        let home = Path::new(r"C:\Users\Anna");
        let directories = [
            FoundDirectory::new(&home.join(&long), [("the-real-index", 7)]).unwrap(),
            FoundDirectory::new(&home.join("Downloads"), [("setup.exe", 1)]).unwrap(),
        ];
        let scan = Arc::new(RuleScan::new(directories.into(), Vec::new()));
        let chosen = Chosen::new(0, scan, egui::Context::default());
        let narrow = Harness::builder().with_size(Vec2::new(420.0, 200.0));
        let show = |ui: &mut Ui, chosen: &mut Chosen| {
            chosen.poll();
            chosen.show(ui, None, |_| false);
        };
        let mut harness = narrow.build_ui_state(themed(show), chosen);
        run_until(&mut harness, |chosen| !chosen.is_sorting());

        let whole = format!("{long}{}the-real-index", std::path::MAIN_SEPARATOR);
        let before = painted(&harness);
        assert!(!before.contains(&whole));
        let cut = before.into_iter().filter(|text| text.contains('…'));
        let cut: Vec<String> = cut.collect();
        let row = harness.get_by_label(whole.as_str()).rect();
        harness.hover_at(row.center());
        harness.run_steps(40);

        assert_eq!(cut.len(), 1);
        assert!(cut[0].starts_with(r"AppData\") && cut[0].ends_with("the-real-index"));
        harness.get_by_label(
            &Path::new("Downloads")
                .join("setup.exe")
                .display()
                .to_string(),
        );
        let style = harness.ctx.global_style();
        let margin = egui::Frame::central_panel(&style).inner_margin;
        let right = harness.ctx.content_rect().right()
            - f32::from(margin.right)
            - style.spacing.scroll.allocated_width()
            - EDGE;
        // Elision leaves up to one character unused on either side of the ellipsis.
        let unused = right - row.right();
        assert!((-0.5..=16.0).contains(&unused), "{row:?} {right}");
        assert!(painted_whole(&harness).contains(&whole));
        assert_eq!(shown(&harness, whole.as_str()).len(), 2);
    }

    #[test]
    fn files_stay_as_the_scan_holds_them_when_the_ordering_dies() {
        let dying = || panic!("the worker of this test dies on purpose");
        let chosen = Chosen::ordered_by(0, three_files(), egui::Context::default(), dying);
        let mut harness = table(chosen);

        run_until(&mut harness, |chosen| !chosen.is_sorting());

        harness.get_by_role_and_label(Role::Label, "Size");
        assert!(harness.query_by_label("Sorting by size").is_none());
        let stored = ["a.tmp", "b.tmp", "c.tmp"];
        assert_eq!(shown(&harness, ".tmp"), stored);
    }

    #[cfg(unix)]
    #[rstest]
    #[case::root(&["/a", "/b"], None)]
    #[case::mixed_roots(&["/home/cache", "home/cache"], None)]
    #[case::shared(&["/home/user/a", "/home/user/ab"], Some("/home/user"))]
    #[case::literal_backslash(&[r"/tmp/a\x", r"/tmp/a\y"], Some("/tmp"))]
    fn common_directory_on_unix(#[case] paths: &[&str], #[case] folder: Option<&str>) {
        check_folder(paths, folder);
    }

    #[cfg(windows)]
    #[rstest]
    #[case::one_directory(&[r"C:\Cache"], Some(r"C:\Cache"))]
    #[case::two_beside_each_other(&[r"C:\Users\Anna\A\x", r"C:\Users\Anna\A\y"], Some(r"C:\Users\Anna\A"))]
    #[case::one_inside_the_other(&[r"C:\Cache\Sub", r"C:\Cache"], Some(r"C:\Cache"))]
    #[case::names_that_begin_alike(&[r"C:\Users\Anna", r"C:\Users\Anna2"], Some(r"C:\Users"))]
    #[case::deeper_names_that_begin_alike(&[r"C:\Cache\Sub\Deep", r"C:\Cache\Sub2"], Some(r"C:\Cache"))]
    #[case::only_the_root(&[r"C:\A", r"C:\B"], None)]
    #[case::the_root_itself(&[r"C:\"], None)]
    #[case::two_drives(&[r"C:\Cache", r"D:\Cache"], None)]
    #[case::only_the_root_of_a_share(&[r"\\server\share\a", r"\\server\share\b"], None)]
    #[case::two_shares_of_a_server(&[r"\\server\one\a", r"\\server\two\a"], None)]
    #[case::a_folder_of_a_share(&[r"\\server\share\Logs\a", r"\\server\share\Logs\b"], Some(r"\\server\share\Logs"))]
    #[case::names_without_a_separator(&["ab", "ac"], None)]
    #[case::nothing(&[], None)]
    fn folder_of_a_rule_is_the_deepest_that_holds_all_its_directories(
        #[case] paths: &[&str],
        #[case] folder: Option<&str>,
    ) {
        check_folder(paths, folder);
    }

    fn check_folder(paths: &[&str], folder: Option<&str>) {
        let found = paths
            .iter()
            .map(|path| FoundDirectory::new(Path::new(path), [("f", 1)]));
        let directories: Vec<FoundDirectory> = found.map(Result::unwrap).collect();

        let expected = folder.map(PathBuf::from);
        assert_eq!(folder_by_components(&directories), expected);
        assert_eq!(folder_of(&directories), expected);
    }

    #[test]
    fn paths_are_told_from_the_folder_of_the_rule_and_whole_where_there_is_none() {
        let scan = |paths: [&str; 2]| {
            let found = paths.map(|path| FoundDirectory::new(Path::new(path), [("f.log", 1)]));
            Arc::new(RuleScan::new(found.map(Result::unwrap).into(), Vec::new()))
        };
        let context = egui::Context::default();
        #[cfg(windows)]
        let (root, old, other) = (r"C:\Logs", r"C:\Logs\Old", r"D:\Logs");
        #[cfg(unix)]
        let (root, old, other) = ("/Logs", "/Logs/Old", "/Other");
        let nested = Chosen::new(0, scan([root, old]), context.clone());
        let apart = Chosen::new(0, scan([root, other]), context);
        let (mut nested, mut apart) = (table(nested), table(apart));

        run_until(&mut nested, |chosen| !chosen.is_sorting());
        run_until(&mut apart, |chosen| !chosen.is_sorting());

        let file = |base: &str| Path::new(base).join("f.log").display().to_string();
        assert_eq!(shown(&nested, ".log"), ["f.log".to_owned(), file("Old")]);
        assert_eq!(shown(&apart, ".log"), [file(root), file(other)]);
        assert_eq!(apart.state().folder(), None);
    }

    /// The folder as components tell it, slow and plain.
    fn folder_by_components(directories: &[FoundDirectory]) -> Option<PathBuf> {
        let (first, rest) = directories.split_first()?;
        let mut folder = first.path().to_path_buf();
        for directory in rest {
            while !directory.path().starts_with(&folder) {
                if !folder.pop() {
                    return None;
                }
            }
        }
        let is_deep = folder
            .components()
            .any(|part| matches!(part, Component::Normal(_)));
        is_deep.then_some(folder)
    }

    /// Up to six paths on two drives and two shares, of names that begin alike.
    fn paths() -> impl Strategy<Value = Vec<String>> {
        #[cfg(unix)]
        let roots = ["/", "/home/", "/home/", "/tmp/", "/mnt/"];
        #[cfg(windows)]
        let roots = [
            r"C:\",
            r"C:\",
            r"C:\",
            r"D:\",
            r"\\server\one\",
            r"\\server\two\",
        ];
        let names = ["a", "a2", "b"];
        let names = prop::collection::vec(prop::sample::select(names.to_vec()), 0..3);
        let path = (prop::sample::select(roots.to_vec()), names);
        let path = path.prop_map(|(root, names)| {
            format!("{root}{}", names.join(std::path::MAIN_SEPARATOR_STR))
        });
        prop::collection::vec(path, 0..6)
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 512,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn folder_found_by_bytes_is_the_one_its_components_tell(paths in paths()) {
            let found = paths.iter().map(|path| FoundDirectory::new(Path::new(path), [("f", 1)]));
            let directories: Vec<FoundDirectory> = found.map(Result::unwrap).collect();

            prop_assert_eq!(folder_of(&directories), folder_by_components(&directories));
        }
    }
}
