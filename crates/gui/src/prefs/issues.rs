use desilt_core::base::Base;
use desilt_core::rule::ValueError;
use desilt_core::winapp2::{Diagnostic, InvalidValue, Problem};
use eframe::egui::{Key, Label, Modifiers, Rect, RichText, ScrollArea, Ui, Vec2};

use crate::label;
use crate::locale::{diagnostics, message, tr};
use crate::source::Issues;
use crate::text::{counted, grouped};
use crate::theme::{self, Palette};

pub(super) fn summary(issues: &Issues) -> String {
    if issues.skipped == 0 {
        counted(issues.diagnostics.len(), "issue")
    } else {
        message("{} skipped", &[&grouped(issues.skipped)])
    }
}

pub(super) fn title(base: Base, issues: &Issues) -> String {
    let name = tr(base.name());
    if issues.skipped == 0 {
        return format!("{name} · {}", summary(issues));
    }
    format!(
        "{name} · {}",
        message("{} skipped", &[&counted(issues.skipped, "rule")])
    )
}

pub(super) fn show(ui: &mut Ui, behind: Rect, base: Base, issues: &Issues) {
    let palette = Palette::of(ui.ctx().theme());
    let why = if issues.skipped == 0 {
        "Desilt could not read the following lines in the rule file"
    } else {
        "Desilt skips an entire rule if it cannot safely interpret every instruction"
    };
    ui.label(RichText::new(tr(why)).color(palette.text_muted));
    ui.add_space(12.0);
    let room = (behind.height() - 156.0).max(super::ROW_HEIGHT);
    let rows = ScrollArea::vertical()
        .id_salt(("issues", base))
        .max_height(room);
    rows.auto_shrink([false, true]).show(ui, |ui| {
        let page = room - super::ROW_HEIGHT;
        for (key, delta) in [(Key::PageDown, -page), (Key::PageUp, page)] {
            if ui.input_mut(|input| input.consume_key(Modifiers::NONE, key)) {
                ui.scroll_with_delta(Vec2::new(0.0, delta));
            }
        }
        for group in issues
            .diagnostics
            .chunk_by(|left, right| left.entry == right.entry)
        {
            let name = group[0].entry.as_deref().unwrap_or(tr("Outside a rule"));
            ui.label(RichText::new(name).font(theme::strong(14.0)));
            for diagnostic in group {
                let text = RichText::new(description(diagnostic)).color(palette.text_muted);
                let line = ui.add(Label::new(text).wrap());
                label::tip(line, &diagnostics::winapp(diagnostic));
            }
            ui.add_space(10.0);
        }
    });
}

fn description(diagnostic: &Diagnostic) -> String {
    let line = message("Line {}", &[&diagnostic.line]);
    let Problem::InvalidValue { key, value, reason } = &diagnostic.problem else {
        return format!(
            "{line} · {}",
            diagnostics::winapp_problem(&diagnostic.problem)
        );
    };
    let why = match reason {
        InvalidValue::FlagWithoutMasks => {
            let flag = value.rsplit('|').next().unwrap_or_default();
            message("Missing file mask before {}", &[&flag])
        }
        InvalidValue::FileKeyShape => tr("Expected a folder followed by a file mask").to_owned(),
        InvalidValue::Value(ValueError::UnterminatedVariable) => {
            tr("Unmatched % sign in the path").to_owned()
        }
        InvalidValue::Value(ValueError::ForbiddenPathCharacter) => {
            tr("Invalid character in the path").to_owned()
        }
        other => diagnostics::winapp_value(*other),
    };
    format!("{line} · {key} · {why}")
}
