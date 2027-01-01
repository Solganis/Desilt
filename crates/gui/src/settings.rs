//! What the window keeps between runs: lines of `key=value` in a file of its own.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::locale::Language;
use desilt_core::base::Base;
use desilt_core::journal;
use eframe::egui::ThemePreference;
use tempfile::NamedTempFile;
use time::error::IndeterminateOffset;
use time::{OffsetDateTime, UtcOffset};

const FILE: &str = "settings.txt";

/// Whether the window is light, dark, or as the system is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    System,
    Light,
    Dark,
}

impl Look {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn preference(self) -> ThemePreference {
        match self {
            Self::System => ThemePreference::System,
            Self::Light => ThemePreference::Light,
            Self::Dark => ThemePreference::Dark,
        }
    }
}

/// Whether the window asks at its start if a newer rule base is out. It goes to the network
/// on its own only once the user turned that on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Updates {
    AtStart,
    #[default]
    Never,
}

impl Updates {
    pub const ALL: [Self; 2] = [Self::AtStart, Self::Never];

    pub fn name(self) -> &'static str {
        match self {
            Self::AtStart => "At start",
            Self::Never => "Never",
        }
    }
}

/// Which rule bases the window uses, initially only the first desktop base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InUse {
    winapp2: bool,
    winapp3: bool,
    developer: bool,
}

impl Default for InUse {
    fn default() -> Self {
        Self {
            winapp2: true,
            winapp3: false,
            developer: false,
        }
    }
}

impl InUse {
    pub fn has(self, base: Base) -> bool {
        match base {
            #[cfg(unix)]
            Base::System => self.winapp2,
            #[cfg(unix)]
            Base::Applications => self.winapp3,
            Base::Winapp2 => self.winapp2,
            Base::Winapp3 => self.winapp3,
            Base::Developer => self.developer,
        }
    }

    pub fn set(&mut self, base: Base, is_on: bool) {
        match base {
            #[cfg(unix)]
            Base::System => self.winapp2 = is_on,
            #[cfg(unix)]
            Base::Applications => self.winapp3 = is_on,
            Base::Winapp2 => self.winapp2 = is_on,
            Base::Winapp3 => self.winapp3 = is_on,
            Base::Developer => self.developer = is_on,
        }
    }
}

/// When the run ended, in seconds since 1970, and the total size of deleted files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastClean {
    pub ended: u64,
    pub bytes: u64,
}

/// Whether the window comes back maximized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Normal,
    Maximized,
}

impl Shown {
    const ALL: [Self; 2] = [Self::Normal, Self::Maximized];

    fn name(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Maximized => "Maximized",
        }
    }
}

/// Where the window stands when it is not maximized, in pixels of the desktop, and how it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// Left, top, right, bottom.
    edges: [i32; 4],
    shown: Shown,
}

impl Placement {
    /// Nothing for a rectangle with no width or no height.
    pub fn new(edges: [i32; 4], shown: Shown) -> Option<Self> {
        let [left, top, right, bottom] = edges;
        (left < right && top < bottom).then_some(Self { edges, shown })
    }

    pub fn edges(self) -> [i32; 4] {
        self.edges
    }

    pub fn shown(self) -> Shown {
        self.shown
    }
}

/// Tells how far the clock of the user was from UTC at a moment.
pub type OffsetAt = fn(OffsetDateTime) -> Result<UtcOffset, IndeterminateOffset>;

/// A clock that is at UTC at every moment.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for the clock of the system, which may not know"
)]
pub fn utc(_: OffsetDateTime) -> Result<UtcOffset, IndeterminateOffset> {
    Ok(UtcOffset::UTC)
}

impl LastClean {
    /// The day it ended on by the clock of the user as it stood then: `5 Oct 2026`.
    pub fn day(self, offset_at: OffsetAt) -> Option<String> {
        let seconds = i64::try_from(self.ended).ok()?;
        let moment = OffsetDateTime::from_unix_timestamp(seconds).ok()?;
        let offset = offset_at(moment).unwrap_or(UtcOffset::UTC);
        let date = moment.to_offset(offset).date();
        Some(if crate::locale::current() == Language::English {
            format!("{} {:.3} {}", date.day(), date.month(), date.year())
        } else {
            crate::text::numeric_date(
                date.year(),
                u32::from(u8::from(date.month())),
                u32::from(date.day()),
            )
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Profile {
    #[default]
    Reviewed,
    Caches,
    Manual,
}

impl Profile {
    pub const ALL: [Self; 3] = [Self::Reviewed, Self::Caches, Self::Manual];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Reviewed => "Reviewed",
            Self::Caches => "Caches only",
            Self::Manual => "Manual",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preferences {
    pub paths: Vec<PathBuf>,
    pub rules: Vec<String>,
    pub projects: Vec<PathBuf>,
    pub profile: Profile,
    pub grouped: bool,
    pub language: Language,
    pub quarantine: bool,
}

impl Preferences {
    fn text(&self) -> String {
        let mut text = String::new();
        let mut line = |key: &str, value: &str| {
            if !value.contains(char::is_control) {
                text.push_str(key);
                text.push('=');
                text.push_str(value);
                text.push('\n');
            }
        };
        for name in &self.rules {
            line("exclude_rule", name);
        }
        for (key, paths) in [("exclude_path", &self.paths), ("project", &self.projects)] {
            for path in paths.iter().filter_map(|p| p.to_str()) {
                line(key, path);
            }
        }
        match self.profile {
            Profile::Reviewed => {}
            Profile::Manual => line("profile", "manual"),
            Profile::Caches => line("profile", "caches"),
        }
        if self.language != Language::English {
            line("language", self.language.code());
        }
        for (key, enabled) in [("grouped", self.grouped), ("quarantine", self.quarantine)] {
            if enabled {
                line(key, "On");
            }
        }
        text
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub preferences: Preferences,
    pub look: Look,
    pub bases: InUse,
    /// The file of rules of their own the user chose, when they chose one.
    pub own_rules: Option<PathBuf>,
    /// The folder for the logs of clean runs the user chose, when they chose one.
    pub logs: Option<PathBuf>,
    pub updates: Updates,
    pub auto_update: bool,
    pub last_clean: Option<LastClean>,
    /// Whether the program sits in the tray, where a window that is closed hides.
    pub tray: bool,
    /// The keys that show and hide the window from anywhere, when the user named some.
    pub tray_keys: Option<String>,
    /// Where the window was when it last closed or hid.
    pub window: Option<Placement>,
}

impl Settings {
    /// A line that says nothing this version knows is passed over.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        let mut language = None;
        let lines = text.split(['\n', '\r']);
        for (key, value) in lines.filter_map(|line| line.split_once('=')) {
            match key {
                "exclude_path" if Path::new(value).is_absolute() => {
                    settings.preferences.paths.push(value.into());
                }
                "exclude_rule" => settings.preferences.rules.push(value.into()),
                "project" if Path::new(value).is_absolute() => {
                    settings.preferences.projects.push(value.into());
                }
                "profile" if value == "manual" => settings.preferences.profile = Profile::Manual,
                "profile" if value == "caches" => settings.preferences.profile = Profile::Caches,
                "grouped" => settings.preferences.grouped = value == "On",
                "language" => language = Some(value),
                "russian" => {
                    settings.preferences.language = if value == "On" {
                        Language::Russian
                    } else {
                        Language::English
                    }
                }
                "quarantine" => settings.preferences.quarantine = value == "On",
                "look" => {
                    let look = Look::ALL.into_iter().find(|look| look.name() == value);
                    settings.look = look.unwrap_or_default();
                }
                "own_rules" => settings.own_rules = Some(PathBuf::from(value)),
                "logs" => settings.logs = Some(PathBuf::from(value)),
                "updates" => {
                    let updates = Updates::ALL.into_iter().find(|asks| asks.name() == value);
                    settings.updates = updates.unwrap_or_default();
                }
                "last_clean" => settings.last_clean = last_clean(value),
                "auto_update" => settings.auto_update = value == "On",
                "tray" => settings.tray = value == "On",
                "tray_keys" => settings.tray_keys = Some(value.to_owned()),
                "window" => settings.window = placement(value),
                _ => {
                    let named = |base: &Base| base.name().eq_ignore_ascii_case(key);
                    let is_on = ["Off", "On"].iter().position(|said| *said == value);
                    if let (Some(base), Some(is_on)) =
                        (Base::DESKTOP.into_iter().find(named), is_on)
                    {
                        settings.bases.set(base, is_on == 1);
                    }
                }
            }
        }
        if let Some(code) = language {
            settings.preferences.language = Language::ALL
                .into_iter()
                .find(|item| item.code().eq_ignore_ascii_case(code))
                .unwrap_or_default();
        }
        settings
    }

    /// A path that is not Unicode, or would not fit one line, is left out.
    pub fn to_text(&self) -> String {
        let path = |key: &str, path: &Option<PathBuf>| {
            let path = path.as_deref().and_then(Path::to_str);
            let path = path.filter(|path| !path.contains(['\n', '\r']));
            path.map(|path| format!("{key}={path}\n"))
        };
        let last_clean = self.last_clean.map(|last| {
            let (ended, bytes) = (last.ended, last.bytes);
            format!("last_clean={ended} {bytes}\n")
        });
        // What a first run would have is not written, so that it can change with the program.
        let asks = (self.updates != Updates::default())
            .then(|| format!("updates={}\n", self.updates.name()));
        let bases = Base::DESKTOP.into_iter().filter_map(|base| {
            let is_on = self.bases.has(base);
            let key = base.name().to_ascii_lowercase();
            let said = if is_on { "On" } else { "Off" };
            (is_on != InUse::default().has(base)).then(|| format!("{key}={said}\n"))
        });
        let keys = self
            .tray_keys
            .as_ref()
            .map(|keys| format!("tray_keys={keys}\n"));
        let window = self.window.map(|placement| {
            let [left, top, right, bottom] = placement.edges;
            let shown = placement.shown.name();
            format!("window={left} {top} {right} {bottom} {shown}\n")
        });
        let lines = [
            Some(format!("look={}\n", self.look.name())),
            Some(bases.collect()),
            Some(self.preferences.text()),
            path("own_rules", &self.own_rules),
            path("logs", &self.logs),
            asks,
            self.auto_update.then(|| "auto_update=On\n".to_owned()),
            last_clean,
            self.tray.then(|| "tray=On\n".to_owned()),
            keys,
            window,
        ];
        lines.into_iter().flatten().collect()
    }

    /// A file that is not there or cannot be read gives the settings of a first run.
    pub fn load(file: &Path) -> Self {
        // Older profiles omit quarantine when permanent deletion is selected.
        fs::read_to_string(file).map_or_else(
            |_| Self {
                preferences: Preferences {
                    quarantine: true,
                    ..Preferences::default()
                },
                ..Self::default()
            },
            |text| Self::parse(&text),
        )
    }

    /// Written beside the file and put in its place whole, so that a write that fails leaves
    /// the settings of before.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let parent = file.parent().unwrap_or(Path::new(""));
        fs::create_dir_all(parent)?;
        let mut beside = NamedTempFile::new_in(parent)?;
        beside.write_all(self.to_text().as_bytes())?;
        beside.persist(file)?;
        Ok(())
    }
}

fn last_clean(value: &str) -> Option<LastClean> {
    let (ended, bytes) = value.split_once(' ')?;
    Some(LastClean {
        ended: ended.parse().ok()?,
        bytes: bytes.parse().ok()?,
    })
}

fn placement(value: &str) -> Option<Placement> {
    let mut words = value.split(' ');
    let mut edge = || words.next()?.parse().ok();
    let edges = [edge()?, edge()?, edge()?, edge()?];
    let shown = words.next()?;
    let shown = Shown::ALL.into_iter().find(|said| said.name() == shown)?;
    Placement::new(edges, shown).filter(|_| words.next().is_none())
}

/// The settings file under the platform's per-user data directory.
pub fn file(local_data: Option<OsString>) -> Option<PathBuf> {
    let home = journal::home(local_data).ok()?;
    Some(home.join(FILE))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;
    use tempfile::TempDir;

    use super::*;

    fn in_use(winapp2: bool, winapp3: bool) -> InUse {
        InUse {
            winapp2,
            winapp3,
            developer: !winapp2,
        }
    }

    #[test]
    fn language_round_trips_and_takes_precedence_over_legacy_russian() {
        for language in Language::ALL {
            let mut settings = Settings::default();
            settings.preferences.language = language;
            assert_eq!(Settings::parse(&settings.to_text()), settings);
        }
        let parsed = |input| Settings::parse(input).preferences.language;
        assert_eq!(parsed("language=it"), Language::Italian);
        assert_eq!(parsed("language=tr"), Language::Turkish);
        assert_eq!(parsed("language=zh-cn"), Language::Chinese);
        assert_eq!(parsed("language=ja"), Language::Japanese);
        assert_eq!(parsed("language=ko"), Language::Korean);
        assert_eq!(parsed("russian=On"), Language::Russian);
        assert_eq!(parsed("russian=Off"), Language::English);
        assert_eq!(parsed("language=pt-br\nrussian=On"), Language::Portuguese);
        assert_eq!(parsed("russian=On\nlanguage=xx"), Language::English);
    }

    fn chosen() -> Settings {
        Settings {
            preferences: Preferences::default(),
            look: Look::Dark,
            bases: in_use(false, true),
            own_rules: Some(PathBuf::from(r"C:\Tools\Mine.ini")),
            logs: Some(PathBuf::from(r"D:\Logs of = and more")),
            updates: Updates::AtStart,
            auto_update: true,
            last_clean: Some(LastClean {
                ended: 1_791_210_153,
                bytes: 2_040_109_466,
            }),
            tray: true,
            tray_keys: Some("Ctrl+Shift+F9".to_owned()),
            window: Placement::new([-1910, 40, -150, 1030], Shown::Maximized),
        }
    }

    #[test]
    fn settings_come_back_as_they_were_written() {
        let chosen = chosen();
        let text = chosen.to_text();

        #[cfg(windows)]
        let bases = "winapp2=Off\nwinapp3=On";
        #[cfg(unix)]
        let bases = "system caches=Off\napplication caches=On";
        let expected = format!(
            "look=Dark\n{bases}\ndeveloper=On\n\
                        own_rules=C:\\Tools\\Mine.ini\n\
                        logs=D:\\Logs of = and more\nupdates=At start\nauto_update=On\n\
                        last_clean=1791210153 2040109466\ntray=On\n\
                        tray_keys=Ctrl+Shift+F9\nwindow=-1910 40 -150 1030 Maximized\n"
        );
        assert_eq!(text, expected);
        assert_eq!(Settings::parse(&text), chosen);
        assert_eq!(Settings::default().to_text(), "look=System\n");
        assert_eq!(Settings::parse("updates=Never\n"), Settings::default());
        assert_eq!(Settings::default().updates, Updates::Never);
        assert!(!Settings::default().auto_update);
        assert!(!Settings::parse("updates=At start\nauto_update=Unknown\n").auto_update);
        assert_eq!(Settings::parse("look=System\n"), Settings::default());
        assert_eq!(Settings::parse("updates=Sometimes\n"), Settings::default());
        assert_eq!(
            Settings::parse("tray=Off\ntray=Perhaps\n"),
            Settings::default()
        );
        let no_keys = Settings::parse("tray_keys=\n");
        assert_eq!(no_keys.tray_keys.as_deref(), Some(""));
        assert_eq!(no_keys.to_text(), "look=System\ntray_keys=\n");
        let said = "winapp2=On\nwinapp3=Off\nwinapp3=Maybe\nwinapp4=On\nrules=C:\\Old.ini\n";
        assert_eq!(Settings::parse(said), Settings::default());
        let with_tools = Settings::parse("developer=On\n");
        assert!(with_tools.bases.has(Base::Developer) && with_tools.bases.has(Base::Winapp2));
        assert_eq!(with_tools.to_text(), "look=System\ndeveloper=On\n");
        assert_eq!(Settings::parse("developer=Off\n"), Settings::default());
        let second = Base::DESKTOP[1].name().to_ascii_uppercase();
        let both = Settings::parse(&format!("{second}=On\n")).bases;
        assert_eq!(
            Base::DESKTOP.map(|base| both.has(base)),
            [true, true, false]
        );
        assert_eq!(
            Base::DESKTOP.map(|base| InUse::default().has(base)),
            [true, false, false]
        );
    }

    #[test]
    fn lines_that_say_nothing_known_are_passed_over() {
        let text = "language=en\nno equals sign\nlook=Purple\nlast_clean=soon 7\nlast_clean=7\n\
                    last_clean=7 many\nlook=Light\n";

        let read = Settings::parse(text);

        let light = Settings {
            look: Look::Light,
            ..Settings::default()
        };
        assert_eq!(read, light);
    }

    #[rstest]
    #[case::normal("0 0 1280 720 Normal", Placement::new([0, 0, 1280, 720], Shown::Normal))]
    #[case::no_width("300 10 300 720 Normal", None)]
    #[case::upside_down("0 720 1280 0 Normal", None)]
    #[case::unknown_state("0 0 1280 720 Tall", None)]
    #[case::three_edges("0 0 1280 Normal", None)]
    #[case::a_word_more("0 0 1280 720 Normal again", None)]
    #[case::not_a_number("left 0 1280 720 Normal", None)]
    #[case::too_far("0 0 4294967296 720 Normal", None)]
    fn window_is_read_only_from_four_edges_around_something_and_how_it_is_shown(
        #[case] value: &str,
        #[case] expected: Option<Placement>,
    ) {
        let read = Settings::parse(&format!("window={value}\n"));

        assert_eq!(read.window, expected);
    }

    #[test]
    fn settings_are_kept_in_a_file_and_a_missing_file_is_a_first_run() {
        let directory = TempDir::new().unwrap();
        let file = directory.path().join("desilt").join("settings.txt");

        let at_first = Settings::load(&file);
        chosen().save(&file).unwrap();
        let sibling = file.with_extension("new");
        fs::write(&sibling, "untouched").unwrap();
        chosen().save(&file).unwrap();
        let kept = Settings::load(&file);
        let onto_a_folder = chosen().save(directory.path());
        let original = fs::metadata(&file).unwrap().permissions();
        let mut read_only = original.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();
        let replaced = Settings::default().save(&file);
        fs::set_permissions(&file, original).unwrap();

        assert!(at_first.preferences.quarantine);
        assert_eq!(kept, chosen());
        assert!(onto_a_folder.is_err());
        // Unix rename checks the directory's write permission even when the file is read-only.
        assert_eq!(replaced.is_ok(), cfg!(unix));
        #[cfg(unix)]
        let expected = Settings::default();
        #[cfg(windows)]
        let expected = chosen();
        assert_eq!(Settings::load(&file), expected);
        let left: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().collect();
        assert_eq!(fs::read_to_string(sibling).unwrap(), "untouched");
        assert_eq!(left.len(), 2);
    }

    #[test]
    fn trash_is_on_for_new_profiles_and_off_stays_off_after_reopening() {
        let folder = TempDir::new().unwrap();
        let file = folder.path().join("settings.txt");
        let mut settings = Settings::load(&file);
        settings.save(&file).unwrap();
        assert!(Settings::load(&file).preferences.quarantine);
        settings.preferences.quarantine = false;
        settings.save(&file).unwrap();
        assert!(!Settings::load(&file).preferences.quarantine);
        assert!(!Settings::parse("look=Light\n").preferences.quarantine);
    }

    #[test]
    fn file_of_the_settings_lies_in_the_folder_of_the_program() {
        let directory = TempDir::new().unwrap();
        let local = directory.path();
        let expected = local.join("desilt").join("settings.txt");
        assert_eq!(file(Some(local.into())), Some(expected));
        assert_eq!(file(None), None);
    }

    #[test]
    fn day_of_the_last_clean_run_is_told_by_the_clock_of_the_user() {
        let last = LastClean {
            ended: 1_791_210_153,
            bytes: 0,
        };
        let late = LastClean {
            ended: 1_791_244_800,
            bytes: 0,
        };
        let east: OffsetAt = |_| Ok(UtcOffset::from_hms(3, 0, 0).unwrap());
        let west: OffsetAt = |_| Ok(UtcOffset::from_hms(-8, 0, 0).unwrap());
        // An hour ahead of UTC until the moment of `late`, an hour behind from then on.
        let turning: OffsetAt = |moment| {
            let hours = if moment.unix_timestamp() < 1_791_244_800 {
                1
            } else {
                -1
            };
            Ok(UtcOffset::from_hms(hours, 0, 0).unwrap())
        };
        let unknown: OffsetAt = |_| Err(IndeterminateOffset);
        let never = LastClean {
            ended: u64::MAX,
            bytes: 0,
        };

        assert_eq!(last.day(utc).unwrap(), "5 Oct 2026");
        crate::locale::set(Language::Russian);
        assert_eq!(last.day(utc).unwrap(), "05.10.2026");
        crate::locale::set(Language::English);
        assert_eq!(late.day(utc).unwrap(), "6 Oct 2026");
        assert_eq!(late.day(east).unwrap(), "6 Oct 2026");
        assert_eq!(late.day(west).unwrap(), "5 Oct 2026");
        assert_eq!(late.day(turning).unwrap(), "5 Oct 2026");
        let just_before = LastClean {
            ended: late.ended - 1,
            bytes: 0,
        };
        assert_eq!(just_before.day(turning).unwrap(), "6 Oct 2026");
        assert_eq!(late.day(unknown).unwrap(), "6 Oct 2026");
        assert_eq!(never.day(utc), None);
    }

    #[test]
    fn each_look_has_a_name_and_asks_egui_for_its_theme() {
        let names = Look::ALL.map(Look::name);
        let preferences = Look::ALL.map(Look::preference);

        assert_eq!(names, ["System", "Light", "Dark"]);
        let expected = [
            ThemePreference::System,
            ThemePreference::Light,
            ThemePreference::Dark,
        ];
        assert_eq!(preferences, expected);
    }

    #[test]
    fn path_that_would_not_fit_one_line_is_left_out_and_cannot_set_another_key() {
        let two_lines = Settings {
            own_rules: Some(PathBuf::from("C:\\Rules\nlook=Dark")),
            logs: Some(PathBuf::from("D:\\Logs\r")),
            ..Settings::default()
        };

        let text = two_lines.to_text();

        assert_eq!(text, "look=System\n");
        let read = Settings::parse("own_rules=C:\\Rules\rlogs=D:\\Logs\r\nlook=Dark");
        let expected = Settings {
            preferences: Preferences::default(),
            look: Look::Dark,
            bases: InUse::default(),
            own_rules: Some(PathBuf::from("C:\\Rules")),
            logs: Some(PathBuf::from("D:\\Logs")),
            updates: Updates::Never,
            auto_update: false,
            last_clean: None,
            tray: false,
            tray_keys: None,
            window: None,
        };
        assert_eq!(read, expected);
    }

    fn settings() -> impl Strategy<Value = Settings> {
        let path = || prop::option::of("[^\\n\\r]{0,24}".prop_map(PathBuf::from));
        let last_clean = (any::<u64>(), any::<u64>());
        let last_clean = last_clean.prop_map(|(ended, bytes)| LastClean { ended, bytes });
        let look = prop::sample::select(Look::ALL.to_vec());
        let updates = (prop::sample::select(Updates::ALL.to_vec()), any::<bool>());
        let paths = (any::<(bool, bool)>(), path(), path());
        let tray = (any::<bool>(), prop::option::of("[^\\n\\r]{0,24}"));
        let shown = prop::sample::select(Shown::ALL.to_vec());
        let window =
            (any::<[i32; 4]>(), shown).prop_map(|(edges, shown)| Placement::new(edges, shown));
        let parts = (
            look,
            paths,
            updates,
            prop::option::of(last_clean),
            (tray, window),
        );
        parts.prop_map(
            |(look, ((winapp2, winapp3), own_rules, logs), updates, last_clean, (tray, window))| {
                Settings {
                    preferences: Preferences::default(),
                    look,
                    bases: in_use(winapp2, winapp3),
                    own_rules,
                    logs,
                    updates: updates.0,
                    auto_update: updates.1,
                    last_clean,
                    tray: tray.0,
                    tray_keys: tray.1,
                    window,
                }
            },
        )
    }

    /// Lines that look like settings here and there, among lines of anything.
    fn any_text() -> impl Strategy<Value = String> {
        let known = "(look|winapp2|winapp3|own_rules|logs|updates|last_clean|window|other)=[A-Za-z0-9 :=\\\\\\r-]{0,16}";
        let line = prop_oneof![any::<String>(), known];
        let ending = prop::sample::select(vec!["\n", "\r\n", "\r", ""]);
        let lines = prop::collection::vec((line, ending), 0..12);
        lines.prop_map(|lines| {
            let lines = lines.into_iter();
            lines.map(|(line, ending)| line + ending).collect()
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 256,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn settings_whose_paths_fit_one_line_come_back_as_they_were_written(kept in settings()) {
            prop_assert_eq!(Settings::parse(&kept.to_text()), kept);
        }

        #[test]
        fn what_is_read_from_any_text_is_written_and_read_back_the_same(text in any_text()) {
            let read = Settings::parse(&text);

            prop_assert_eq!(Settings::parse(&read.to_text()), read);
        }
    }
}
