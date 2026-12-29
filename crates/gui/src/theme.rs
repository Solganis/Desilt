//! The look: a neutral palette with one blue accent, light and dark, Segoe UI and Material symbols.

#[cfg(windows)]
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Margin,
    Shadow, Stroke, Style, TextStyle, Theme, Vec2, Visuals,
};

use crate::locale::Language;

const ICONS: &str = "icons";
const STRONG: &str = "strong";
/// The reds Windows shows under its own close button, the same in both themes.
pub const CLOSE_HOVERED: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);
pub const CLOSE_PRESSED: Color32 = Color32::from_rgb(0xA8, 0x24, 0x18);

/// Material Symbols Outlined, the ones kept in `assets/icons.ttf` that the window shows.
pub mod icon {
    pub const SEARCH: &str = "\u{ef7a}";
    pub const SETTINGS: &str = "\u{e8b8}";
    pub const ARROW_BACK: &str = "\u{e5c4}";
    pub const EXPAND_MORE: &str = "\u{e5cf}";
    pub const WARNING: &str = "\u{f083}";
    pub const SHIELD: &str = "\u{e9e0}";
    pub const CHECK: &str = "\u{e668}";
    pub const INFO: &str = "\u{e88e}";
}

/// The color tokens of the design, each with one job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub background: Color32,
    /// The bar and a control that is switched off.
    pub sunk: Color32,
    pub line: Color32,
    pub hovered: Color32,
    pub pressed: Color32,
    pub selected: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hovered: Color32,
    pub accent_pressed: Color32,
    pub on_accent: Color32,
    pub caution: Color32,
    pub caution_background: Color32,
    pub danger: Color32,
    pub danger_hovered: Color32,
    pub danger_pressed: Color32,
    pub on_danger: Color32,
    /// What dims the window behind a dialog.
    pub scrim: Color32,
}

impl Palette {
    pub const LIGHT: Self = Self {
        background: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        sunk: Color32::from_rgb(0xF3, 0xF4, 0xF6),
        line: Color32::from_rgb(0xE1, 0xE4, 0xE8),
        hovered: Color32::from_rgb(0xEB, 0xEE, 0xF2),
        pressed: Color32::from_rgb(0xDF, 0xE3, 0xE9),
        selected: Color32::from_rgb(0xE2, 0xEB, 0xFA),
        text: Color32::from_rgb(0x1B, 0x1D, 0x21),
        text_muted: Color32::from_rgb(0x5A, 0x61, 0x6D),
        accent: Color32::from_rgb(0x25, 0x58, 0xB0),
        accent_hovered: Color32::from_rgb(0x1E, 0x4A, 0x96),
        accent_pressed: Color32::from_rgb(0x18, 0x3C, 0x7A),
        on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        caution: Color32::from_rgb(0x8A, 0x53, 0x00),
        caution_background: Color32::from_rgb(0xFF, 0xF3, 0xDC),
        danger: Color32::from_rgb(0xB3, 0x26, 0x1E),
        danger_hovered: Color32::from_rgb(0x96, 0x20, 0x1A),
        danger_pressed: Color32::from_rgb(0x7A, 0x1A, 0x15),
        on_danger: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        // #101216 at 40 per cent.
        scrim: Color32::from_rgba_premultiplied(6, 7, 9, 102),
    };

    pub const DARK: Self = Self {
        background: Color32::from_rgb(0x16, 0x18, 0x1C),
        sunk: Color32::from_rgb(0x1E, 0x21, 0x26),
        line: Color32::from_rgb(0x2D, 0x31, 0x38),
        hovered: Color32::from_rgb(0x26, 0x2A, 0x31),
        pressed: Color32::from_rgb(0x2F, 0x34, 0x3C),
        selected: Color32::from_rgb(0x22, 0x34, 0x4F),
        text: Color32::from_rgb(0xE6, 0xE8, 0xEB),
        text_muted: Color32::from_rgb(0xA2, 0xA9, 0xB4),
        accent: Color32::from_rgb(0x8C, 0xB4, 0xFF),
        accent_hovered: Color32::from_rgb(0xA8, 0xC6, 0xFF),
        accent_pressed: Color32::from_rgb(0xC2, 0xD7, 0xFF),
        on_accent: Color32::from_rgb(0x0B, 0x1E, 0x40),
        caution: Color32::from_rgb(0xF2, 0xB8, 0x66),
        caution_background: Color32::from_rgb(0x2E, 0x26, 0x17),
        danger: Color32::from_rgb(0xFF, 0x8A, 0x80),
        danger_hovered: Color32::from_rgb(0xFF, 0xA5, 0x9D),
        danger_pressed: Color32::from_rgb(0xFF, 0xC0, 0xBA),
        on_danger: Color32::from_rgb(0x3B, 0x09, 0x05),
        scrim: Color32::from_black_alpha(140),
    };

    pub fn of(theme: Theme) -> Self {
        match theme {
            Theme::Light => Self::LIGHT,
            Theme::Dark => Self::DARK,
        }
    }

    fn style(self, theme: Theme) -> Style {
        let mut style = Style {
            visuals: theme.default_visuals(),
            ..Style::default()
        };
        self.tint(&mut style.visuals);
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (TextStyle::Button, strong(14.0)),
            (TextStyle::Heading, strong(16.0)),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 4.0);
        style.spacing.menu_margin = Margin::symmetric(8, 5);
        // Reserve the full mouse target and gap so expanding the thumb never covers a row.
        style.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 12.0,
            floating_width: 9.0,
            floating_allocated_width: 18.0,
            handle_min_length: 44.0,
            foreground_color: true,
            interact_handle_opacity: 1.0,
            interact_background_opacity: 1.0,
            ..egui::style::ScrollStyle::thin()
        };
        // A row is as tall as what stands in it, not as a button of egui.
        style.spacing.interact_size.y = 16.0;
        style
    }

    fn tint(self, visuals: &mut Visuals) {
        visuals.panel_fill = self.background;
        visuals.window_fill = self.background;
        visuals.window_stroke = Stroke::new(1.0, self.line);
        visuals.menu_corner_radius = CornerRadius::same(4);
        visuals.table.cell_margin = Margin::ZERO;
        visuals.popup_shadow = Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: Color32::from_black_alpha(46),
        };
        visuals.extreme_bg_color = self.background;
        visuals.faint_bg_color = self.sunk;
        visuals.hyperlink_color = self.accent;
        visuals.warn_fg_color = self.caution;
        visuals.error_fg_color = self.caution;
        // A control that is switched off draws itself so and is not faded on top of that.
        visuals.disabled_alpha = 1.0;
        visuals.selection.bg_fill = self.selected;
        visuals.selection.stroke = Stroke::new(2.0, self.accent);
        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_fill = self.background;
        widgets.noninteractive.weak_bg_fill = self.background;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.line);
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        let states = [
            (&mut widgets.inactive, self.sunk, self.line, self.text_muted),
            (
                &mut widgets.hovered,
                self.hovered,
                self.text_muted,
                self.text,
            ),
            (&mut widgets.active, self.pressed, self.accent, self.text),
            (&mut widgets.open, self.hovered, self.text_muted, self.text),
        ];
        for (state, fill, line, ink) in states {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, line);
            state.fg_stroke = Stroke::new(1.0, ink);
            state.corner_radius = CornerRadius::same(4);
            state.expansion = 0.0;
        }
    }
}

/// Segoe UI Semibold at `size`.
pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(STRONG.into()))
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

#[cfg(windows)]
const FONT_PAIR: [&str; 2] = ["segoeui.ttf", "seguisb.ttf"];
#[cfg(target_os = "linux")]
const FONT_PAIR: [&str; 2] = ["DejaVuSans.ttf", "DejaVuSans-Bold.ttf"];
#[cfg(target_os = "macos")]
const FONT_PAIR: [&str; 2] = ["Arial.ttf", "Arial Bold.ttf"];

#[cfg(windows)]
pub fn system_fonts() -> Option<PathBuf> {
    let windows = env::var_os("WINDIR")?;
    Some(Path::new(&windows).join("Fonts"))
}

#[cfg(unix)]
pub fn system_fonts() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    let roots = [
        "/usr/share/fonts/truetype/dejavu",
        "/usr/share/fonts/dejavu-sans-fonts",
        "/usr/share/fonts/TTF",
    ];
    #[cfg(target_os = "macos")]
    let roots = ["/System/Library/Fonts/Supplemental"];
    roots
        .into_iter()
        .map(PathBuf::from)
        .find(|root| root.join(FONT_PAIR[0]).is_file())
}

/// Fonts start to work with the pass after this one.
pub fn install(context: &egui::Context, system_fonts: Option<&Path>) {
    context.set_fonts(fonts(system_fonts));
    for theme in [Theme::Light, Theme::Dark] {
        context.set_style_of(theme, Palette::of(theme).style(theme));
    }
}

const CJK: [Language; 3] = [Language::Chinese, Language::Japanese, Language::Korean];

#[cfg(windows)]
fn faces(language: Language) -> &'static [(&'static str, u32)] {
    match language {
        Language::Chinese => &[("msyh.ttc", 1), ("simsun.ttc", 0)],
        Language::Japanese => &[("YuGothM.ttc", 1), ("meiryo.ttc", 0), ("msgothic.ttc", 0)],
        Language::Korean => &[("malgun.ttf", 0), ("gulim.ttc", 0)],
        _ => &[],
    }
}

#[cfg(target_os = "macos")]
fn faces(language: Language) -> &'static [(&'static str, u32)] {
    match language {
        Language::Chinese => &[("/System/Library/Fonts/PingFang.ttc", 2)],
        Language::Japanese => &[("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", 0)],
        Language::Korean => &[("/System/Library/Fonts/AppleSDGothicNeo.ttc", 0)],
        _ => &[],
    }
}

#[cfg(target_os = "linux")]
fn faces(language: Language) -> &'static [(&'static str, u32)] {
    macro_rules! noto {
        ($index:literal, $other:literal) => {
            &[
                (
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                    $index,
                ),
                (
                    "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
                    $index,
                ),
                ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", $index),
                ("/usr/share/fonts/noto/NotoSansCJK-Regular.ttc", $index),
                ($other, 0),
            ]
        };
    }
    match language {
        Language::Chinese => noto!(2, "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc"),
        Language::Japanese => noto!(0, "/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf"),
        Language::Korean => noto!(1, "/usr/share/fonts/truetype/nanum/NanumGothic.ttf"),
        _ => &[],
    }
}

fn add_face(
    fonts: &mut FontDefinitions,
    candidates: &[(&str, u32)],
    root: &Path,
    previous: &FontDefinitions,
) {
    for &(file, index) in candidates {
        if fonts.font_data.contains_key(file) {
            return;
        }
        let cached = previous
            .font_data
            .get(file)
            .map(|data| Arc::clone(&data.font));
        let bytes = cached.or_else(|| {
            fs::read(root.join(file))
                .ok()
                .map(|bytes| Arc::new(bytes) as _)
        });
        if let Some(bytes) = bytes {
            let face = FontData::from_blob(bytes, index);
            fonts.font_data.insert(file.to_owned(), Arc::new(face));
            for family in [
                FontFamily::Proportional,
                FontFamily::Name(STRONG.into()),
                FontFamily::Monospace,
            ] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push(file.to_owned());
            }
            return;
        }
    }
}

pub fn select_language(context: &egui::Context, language: Language, menu: bool) {
    language_fonts(context, language, menu);
    crate::locale::set(if available(context, language) {
        language
    } else {
        Language::English
    });
}

fn language_fonts(context: &egui::Context, language: Language, menu: bool) {
    let key = egui::Id::unique("language fonts");
    let wanted = (CJK.contains(&language).then_some(language), menu);
    let current = context
        .data(|data| data.get_temp::<(Option<Language>, bool)>(key))
        .unwrap_or_default();
    if wanted == current {
        return;
    }
    context.data_mut(|data| {
        data.insert_temp(key, wanted);
        for script in CJK {
            data.remove::<bool>(key.with(script.code()));
        }
    });
    let previous = context.fonts(|fonts| fonts.definitions().clone());
    let mut definitions = previous.clone();
    for script in CJK {
        for &(file, _) in faces(script) {
            if definitions.font_data.remove(file).is_some() {
                for family in definitions.families.values_mut() {
                    family.retain(|name| name != file);
                }
            }
        }
    }
    let directory = system_fonts();
    let root = directory.as_deref().unwrap_or(Path::new("/"));
    if let Some(primary) = wanted.0 {
        add_face(&mut definitions, faces(primary), root, &previous);
    }
    if menu {
        for other in CJK {
            if other != language {
                add_face(&mut definitions, faces(other), root, &previous);
            }
        }
    }
    context.set_fonts(definitions);
    context.request_discard("language fonts changed");
}

pub fn required_font(language: Language) -> &'static str {
    faces(language)
        .first()
        .map_or("", |(file, _)| file.rsplit('/').next().unwrap_or_default())
}

fn available(context: &egui::Context, language: Language) -> bool {
    if !CJK.contains(&language) {
        return true;
    }
    let key = egui::Id::unique("language fonts").with(language.code());
    if let Some(covered) = context.data(|data| data.get_temp::<bool>(key)) {
        return covered;
    }
    let covered = context.fonts_mut(|fonts| {
        let loaded = faces(language)
            .iter()
            .any(|(file, _)| fonts.definitions().font_data.contains_key(*file));
        let body = FontId::proportional(14.0);
        loaded.then(|| {
            fonts.has_glyphs(&body, language.name())
                && language.source().lines().all(|row| {
                    let (_, text) = row.split_once('|').unwrap_or_default();
                    fonts.has_glyphs(&body, text)
                })
        })
    });
    // A pending set_fonts takes effect on the next pass if this one has laid out text.
    if let Some(result) = covered {
        context.data_mut(|data| data.insert_temp(key, result));
    }
    covered.unwrap_or(false)
}

pub fn language_name(context: &egui::Context, language: Language) -> &'static str {
    if available(context, language) {
        language.name()
    } else {
        match language {
            Language::Chinese => "Chinese (Simplified)",
            Language::Japanese => "Japanese",
            _ => "Korean",
        }
    }
}

/// Segoe UI keeps more room above its capitals than below, which put a button's text 2 px low at 14 px.
fn raised() -> FontTweak {
    FontTweak {
        y_offset_factor: -0.14,
        ..FontTweak::default()
    }
}

/// Keep egui's own fonts for missing system faces and glyphs.
fn fonts(system_fonts: Option<&Path>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let body = fonts.families.get(&FontFamily::Proportional);
    let fallback = body.cloned().unwrap_or_default();
    let strong = FontFamily::Name(STRONG.into());
    fonts.families.insert(strong.clone(), fallback);
    let mut add = |name: &str, data: FontData, family: FontFamily| {
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
        let names = fonts.families.entry(family).or_default();
        names.insert(0, name.to_owned());
    };
    let icons = FontData::from_static(include_bytes!("../assets/icons.ttf"));
    add(ICONS, icons, FontFamily::Name(ICONS.into()));
    for (file, family) in [
        (FONT_PAIR[0], FontFamily::Proportional),
        (FONT_PAIR[1], strong),
    ] {
        let bytes = system_fonts.and_then(|fonts| fs::read(fonts.join(file)).ok());
        if let Some(bytes) = bytes {
            add(file, FontData::from_owned(bytes).tweak(raised()), family);
        }
    }
    fonts
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use tempfile::TempDir;

    use super::*;
    use crate::testing::themed;

    fn first_of<'fonts>(fonts: &'fonts FontDefinitions, family: &FontFamily) -> &'fonts str {
        &fonts.families[family][0]
    }

    fn brought_along() -> Vec<String> {
        FontDefinitions::default().families[&FontFamily::Proportional].clone()
    }

    #[test]
    fn segoe_ui_comes_before_the_fonts_of_egui_and_the_icons_have_a_family_of_their_own() {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(FONT_PAIR[0]), b"regular").unwrap();
        fs::write(directory.path().join(FONT_PAIR[1]), b"semibold").unwrap();

        let fonts = fonts(Some(directory.path()));

        let strong = FontFamily::Name(STRONG.into());
        assert_eq!(first_of(&fonts, &FontFamily::Proportional), FONT_PAIR[0]);
        assert_eq!(first_of(&fonts, &strong), FONT_PAIR[1]);
        assert_eq!(
            fonts.families[&FontFamily::Proportional][1..],
            brought_along()
        );
        assert_eq!(fonts.families[&strong][1..], brought_along());
        assert_eq!(fonts.families[&FontFamily::Name(ICONS.into())], [ICONS]);
        assert_eq!(
            fonts.font_data[FONT_PAIR[0]].font.as_ref().as_ref(),
            b"regular"
        );
        assert_eq!(
            fonts.font_data[FONT_PAIR[1]].font.as_ref().as_ref(),
            b"semibold"
        );
        let raised = [FONT_PAIR[0], FONT_PAIR[1], ICONS];
        let raised = raised.map(|name| fonts.font_data[name].tweak.y_offset_factor);
        assert_eq!(raised, [-0.14, -0.14, 0.0]);
    }

    #[test]
    fn fonts_of_egui_serve_where_segoe_ui_is_not_found() {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(FONT_PAIR[1]), b"semibold").unwrap();

        let (nowhere, without_regular) = (fonts(None), fonts(Some(directory.path())));

        let strong = FontFamily::Name(STRONG.into());
        assert_eq!(nowhere.families[&FontFamily::Proportional], brought_along());
        assert_eq!(nowhere.families[&strong], brought_along());
        assert_eq!(nowhere.families[&FontFamily::Name(ICONS.into())], [ICONS]);
        assert_eq!(
            without_regular.families[&FontFamily::Proportional],
            brought_along()
        );
        assert_eq!(first_of(&without_regular, &strong), FONT_PAIR[1]);
    }

    #[cfg(windows)]
    #[test]
    fn system_fonts_are_looked_for_in_the_fonts_directory_of_windows() {
        let windows = env::var_os("WINDIR").map(PathBuf::from);

        assert_eq!(system_fonts(), windows.map(|windows| windows.join("Fonts")));
        assert!(system_fonts().is_some_and(|fonts| fonts.ends_with("Fonts")));
    }

    #[test]
    fn a_collection_is_loaded_only_once_and_the_first_face_wins() {
        let mut definitions = fonts(None);
        let (file, _) = faces(Language::Chinese)[0];
        let font = FontData::from_static(include_bytes!("../assets/icons.ttf"));
        definitions
            .font_data
            .insert(file.to_owned(), Arc::new(font));
        let before = definitions.clone();
        let directory = TempDir::new().unwrap();
        add_face(
            &mut definitions,
            faces(Language::Chinese),
            directory.path(),
            &before,
        );
        assert_eq!(definitions.font_data[file].index, 0);
        assert_eq!(definitions.families, before.families);
        assert_eq!(required_font(Language::English), "");
    }

    #[test]
    fn fallback_face_is_shared_across_families_and_reused_without_reading_it_again() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        let fallback = "fallback.ttf";
        let choices = [("missing.ttc", 1), (fallback, 0)];
        let mut previous = fonts(None);
        add_face(&mut previous, &choices, root, &fonts(None));
        assert!(!previous.font_data.contains_key(fallback));
        fs::write(root.join(fallback), include_bytes!("../assets/icons.ttf")).unwrap();
        let mut loaded = fonts(None);
        add_face(&mut loaded, &choices, root, &previous);
        fs::remove_file(root.join(fallback)).unwrap();
        let mut reused = fonts(None);
        add_face(&mut reused, &choices, root, &loaded);
        assert!(Arc::ptr_eq(
            &loaded.font_data[fallback].font,
            &reused.font_data[fallback].font
        ));
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            FontFamily::Name(STRONG.into()),
        ] {
            assert_eq!(reused.families[&family].last().unwrap(), fallback);
            assert_eq!(reused.families[&family], loaded.families[&family]);
        }
    }

    fn check_catalog(ctx: &egui::Context, language: Language, expected: bool) {
        assert_eq!(available(ctx, language), expected);
        assert_eq!(crate::locale::current() == language, expected);
        if expected {
            for font in [FontId::proportional(14.0), strong(14.0)] {
                ctx.fonts_mut(|fonts| {
                    for line in language.source().lines() {
                        let text = line.split_once('|').unwrap().1;
                        assert!(fonts.has_glyphs(&font, text), "{language:?}: {text}");
                    }
                });
            }
        }
    }

    #[test]
    fn language_switch_keeps_only_the_selected_face_and_covers_its_catalog() {
        let show = |ui: &mut egui::Ui, (language, menu): &mut (Language, bool)| {
            ui.label("Layout before the font change");
            select_language(ui.ctx(), *language, *menu);
        };
        let mut view = Harness::new_ui_state(themed(show), (Language::English, false));
        for language in CJK {
            let font = required_font(language);
            assert!(matches!(
                Path::new(font).extension().and_then(|ext| ext.to_str()),
                Some("ttf" | "ttc")
            ));
            assert_ne!(language_name(&view.ctx, language), language.name());
            *view.state_mut() = (language, true);
            view.run_steps(3);
            let directory = system_fonts();
            let root = directory.as_deref().unwrap_or(Path::new("/"));
            let installed = faces(language)
                .iter()
                .any(|(file, _)| root.join(file).is_file());
            assert_eq!(available(&view.ctx, language), installed);
            view.state_mut().1 = false;
            view.run_steps(3);
            check_catalog(&view.ctx, language, installed);
            *view.state_mut() = (Language::English, false);
            view.run_steps(3);
            check_catalog(&view.ctx, language, false);
        }
    }

    #[test]
    fn every_icon_the_window_names_is_in_the_font_it_ships() {
        let named = [
            icon::SEARCH,
            icon::SETTINGS,
            icon::ARROW_BACK,
            icon::EXPAND_MORE,
            icon::WARNING,
            icon::SHIELD,
            icon::CHECK,
            icon::INFO,
        ];
        let show = move |ui: &mut egui::Ui, found: &mut Vec<bool>| {
            let font = icon_font(16.0);
            let glyphs = named.into_iter().chain(["a"]);
            let has = |glyph| ui.ctx().fonts_mut(|fonts| fonts.has_glyphs(&font, glyph));
            *found = glyphs.map(has).collect();
        };
        let mut harness = Harness::new_ui_state(themed(show), Vec::new());

        harness.run();

        assert_eq!(harness.state()[..8], [true; 8]);
        assert_eq!(harness.state()[8..], [false]);
    }

    fn hex(color: Color32) -> String {
        format!("{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
    }

    /// The tokens in the order the design lists them, without the ones the window does not use.
    fn tokens(palette: Palette) -> String {
        let listed = [
            palette.background,
            palette.sunk,
            palette.line,
            palette.hovered,
            palette.pressed,
            palette.selected,
            palette.text,
            palette.text_muted,
            palette.accent,
            palette.accent_hovered,
            palette.accent_pressed,
            palette.on_accent,
            palette.caution,
            palette.caution_background,
            palette.danger,
            palette.danger_hovered,
            palette.danger_pressed,
            palette.on_danger,
        ];
        listed.map(hex).join(" ")
    }

    /// How far apart two colors are in lightness, as the accessibility guidelines count it.
    fn contrast(ink: Color32, ground: Color32) -> f32 {
        let lightness = |color: Color32| {
            let linear = [color.r(), color.g(), color.b()].map(|channel| {
                let share = f32::from(channel) / 255.0;
                if share <= 0.039_28 {
                    share / 12.92
                } else {
                    ((share + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
        };
        let (lighter, darker) = (
            lightness(ink).max(lightness(ground)),
            lightness(ink).min(lightness(ground)),
        );
        (lighter + 0.05) / (darker + 0.05)
    }

    #[test]
    fn palettes_hold_the_tokens_of_the_design() {
        assert_eq!(
            tokens(Palette::LIGHT),
            "FFFFFF F3F4F6 E1E4E8 EBEEF2 DFE3E9 E2EBFA 1B1D21 5A616D 2558B0 1E4A96 183C7A FFFFFF \
             8A5300 FFF3DC B3261E 96201A 7A1A15 FFFFFF"
        );
        assert_eq!(
            tokens(Palette::DARK),
            "16181C 1E2126 2D3138 262A31 2F343C 22344F E6E8EB A2A9B4 8CB4FF A8C6FF C2D7FF 0B1E40 \
             F2B866 2E2617 FF8A80 FFA59D FFC0BA 3B0905"
        );
        let scrims = [Palette::LIGHT, Palette::DARK].map(|palette| palette.scrim.to_array());
        assert_eq!(scrims, [[6, 7, 9, 102], [0, 0, 0, 140]]);
        assert_eq!(
            [CLOSE_HOVERED, CLOSE_PRESSED].map(hex),
            ["C42B1C", "A82418"]
        );
    }

    #[test]
    fn text_stands_out_from_what_is_behind_it_in_both_themes() {
        for palette in [Palette::LIGHT, Palette::DARK] {
            let pairs = [
                (palette.text, palette.background),
                (palette.text_muted, palette.background),
                (palette.text_muted, palette.sunk),
                (palette.accent, palette.background),
                (palette.on_accent, palette.accent),
                (palette.on_accent, palette.accent_hovered),
                (palette.on_danger, palette.danger),
                (palette.on_danger, palette.danger_hovered),
                (palette.caution, palette.caution_background),
                (palette.text, palette.caution_background),
                (palette.text, palette.selected),
                (Color32::WHITE, CLOSE_HOVERED),
            ];
            for (ink, ground) in pairs {
                let apart = contrast(ink, ground);
                assert!(apart >= 4.5, "{} on {}: {apart}", hex(ink), hex(ground));
            }
        }
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
    }

    #[test]
    fn each_theme_gets_its_own_colors_and_text_sizes() {
        let context = egui::Context::default();

        install(&context, None);

        for (theme, palette) in [(Theme::Light, Palette::LIGHT), (Theme::Dark, Palette::DARK)] {
            let style = context.style_of(theme);
            let visuals = &style.visuals;
            let widgets = &visuals.widgets;
            assert_eq!(Palette::of(theme), palette);
            assert_eq!(visuals.panel_fill, palette.background);
            assert_eq!(visuals.window_fill, palette.background);
            assert_eq!(widgets.noninteractive.fg_stroke.color, palette.text);
            assert_eq!(widgets.noninteractive.bg_stroke.color, palette.line);
            assert_eq!(widgets.hovered.bg_fill, palette.hovered);
            assert_eq!(widgets.active.bg_fill, palette.pressed);
            assert_eq!(widgets.inactive.fg_stroke.color, palette.text_muted);
            assert_eq!(visuals.selection.bg_fill, palette.selected);
            assert_eq!(visuals.selection.stroke.color, palette.accent);
            assert_eq!(visuals.dark_mode, theme == Theme::Dark);
            assert!((visuals.disabled_alpha - 1.0).abs() < f32::EPSILON);
            assert_eq!(
                style.text_styles[&TextStyle::Body],
                FontId::proportional(14.0)
            );
            assert_eq!(style.text_styles[&TextStyle::Heading], strong(16.0));
        }
        assert_eq!(
            icon_font(20.0),
            FontId::new(20.0, FontFamily::Name(ICONS.into()))
        );
    }
}
