//! Rename many files at once, and "Who's using this?".

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use tern_core::rename::{Case, Planned, Rule, plan};
use tern_ui::{icon, palette};
use tern_win::holders::{self, Found, Holder};
use tern_win::ops::Op;

use crate::Files;
use crate::actions::Why;

pub enum Dialog {
    Rename {
        rule: Rule,
        /// Name and whether it is a folder, in screen order.
        chosen: Vec<(String, bool)>,
        others: Vec<String>,
    },
    Holders {
        paths: Vec<PathBuf>,
        found: Option<Result<Found, String>>,
        looking: Option<Receiver<Result<Found, String>>>,
        /// Opened by itself because a delete failed.
        after_delete: bool,
    },
}

fn look(paths: Vec<PathBuf>, ctx: egui::Context) -> Receiver<Result<Found, String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // Gives a program that was just closed a moment to let go.
        std::thread::sleep(std::time::Duration::from_millis(250));
        // Fails only if the dialog has been closed.
        let _ = tx.send(holders::find(&paths).map_err(|e| e.to_string()));
        ctx.request_repaint();
    });
    rx
}

impl Files {
    pub fn bulk_rename(&mut self) {
        if self.folder().is_none() || self.selection.len() < 2 {
            return;
        }
        let mut chosen = Vec::new();
        let mut others = Vec::new();
        for &i in &self.shown {
            let entry = &self.entries[i];
            if self.selection.contains(i) {
                chosen.push((entry.name.clone(), entry.is_dir));
            } else {
                others.push(entry.name.clone());
            }
        }
        // Items filtered out of view still take up their names.
        others.extend(
            (0..self.entries.len())
                .filter(|i| !self.shown.contains(i))
                .map(|i| self.entries[i].name.clone()),
        );
        self.dialog = Some(Dialog::Rename {
            rule: Rule {
                start: 1,
                ..Rule::default()
            },
            chosen,
            others,
        });
    }

    pub fn whos_using(&mut self, ctx: &egui::Context) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.dialog = Some(Dialog::Holders {
            looking: Some(look(paths.clone(), ctx.clone())),
            paths,
            found: None,
            after_delete: false,
        });
    }

    /// Opens "Who's using this?" already answered, unless another dialog is up.
    pub fn show_blocked(&mut self, paths: Vec<PathBuf>, found: Found) {
        if self.dialog.is_none() {
            self.dialog = Some(Dialog::Holders {
                paths,
                found: Some(Ok(found)),
                looking: None,
                after_delete: true,
            });
        }
    }

    /// Renames every planned file in one step, so one undo reverses it all.
    pub fn apply_rename(&mut self, planned: &[Planned], ctx: &egui::Context) {
        let Some(folder) = self.folder() else { return };
        let pairs: Vec<(PathBuf, PathBuf)> = planned
            .iter()
            .filter(|p| p.problem.is_none() && p.from != p.to)
            .map(|p| (folder.join(&p.from), folder.join(&p.to)))
            .collect();
        if !pairs.is_empty() {
            self.run(Op::Restore { pairs }, Why::User, ctx);
        }
    }

    fn rename_dialog(ui: &mut Ui, rule: &mut Rule, planned: &[Planned]) -> (bool, bool) {
        let p = palette(ui.ctx());
        egui::Grid::new("rule")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                let field = |ui: &mut Ui, label: &str, hint: &str, value: &mut String| {
                    ui.label(label);
                    let edit = egui::TextEdit::singleline(value)
                        .hint_text(hint)
                        .desired_width(300.0);
                    ui.add(edit).widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::TextInput, true, label)
                    });
                    ui.end_row();
                };
                field(
                    ui,
                    "New name",
                    "keep names, or e.g. Holiday ##",
                    &mut rule.pattern,
                );
                field(ui, "Find", "text to replace", &mut rule.find);
                field(ui, "Replace with", "", &mut rule.replace);
                field(ui, "Add before", "", &mut rule.prefix);
                field(ui, "Add after", "", &mut rule.suffix);
                ui.label("Letters");
                ui.horizontal(|ui| {
                    for (case, label) in [
                        (Case::Keep, "Keep"),
                        (Case::Lower, "lower"),
                        (Case::Upper, "UPPER"),
                        (Case::Title, "Title"),
                    ] {
                        ui.radio_value(&mut rule.case, case, label);
                    }
                });
                ui.end_row();
                ui.label("Number from");
                ui.add(egui::DragValue::new(&mut rule.start));
                ui.end_row();
            });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .auto_shrink(false)
            .show_rows(ui, 20.0, planned.len(), |ui, range| {
                for item in &planned[range] {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&item.from).color(p.muted));
                        ui.label(egui::RichText::new("→").color(p.muted));
                        match item.problem {
                            Some(problem) => {
                                let text = format!("{}  ({problem})", item.to);
                                ui.label(egui::RichText::new(text).color(p.bad));
                            }
                            None => {
                                ui.label(&item.to);
                            }
                        }
                    });
                }
            });
        ui.add_space(8.0);
        let changes = planned.iter().filter(|i| i.from != i.to).count();
        let blocked = planned.iter().any(|i| i.problem.is_some());
        let (mut apply, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            let ready = changes > 0 && !blocked;
            let label = format!("Rename {changes} files");
            apply = ui.add_enabled(ready, egui::Button::new(label)).clicked();
            cancel = ui.button("Cancel").clicked();
        });
        (apply, cancel)
    }

    /// What is being asked about, under the heading.
    fn holders_header(ui: &mut Ui, paths: &[PathBuf], after_delete: bool) {
        let p = palette(ui.ctx());
        let what = match paths {
            [one] => one.file_name().map_or_else(
                || one.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            many => format!("{} items", many.len()),
        };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(icon::LOCK).size(24.0).color(p.accent));
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.heading(if after_delete {
                    "Couldn't delete: it's in use"
                } else {
                    "Who's using this?"
                });
                let what = egui::RichText::new(what).color(p.muted);
                ui.add(egui::Label::new(what).truncate());
            });
        });
    }

    /// A large mark and a line or two, for when there is no list to show.
    fn nothing_listed(ui: &mut Ui, mark: &str, colour: egui::Color32, title: &str, note: &str) {
        let p = palette(ui.ctx());
        ui.vertical_centered(|ui| {
            ui.add_space(18.0);
            ui.label(egui::RichText::new(mark).size(32.0).color(colour));
            ui.label(egui::RichText::new(title).size(16.0));
            ui.label(egui::RichText::new(note).small().color(p.muted));
            ui.add_space(18.0);
        });
    }

    /// One program in the list. True if the list should be looked up again.
    fn holder_row(&mut self, ui: &mut Ui, holder: &Holder) -> bool {
        let p = palette(ui.ctx());
        let mut again = false;
        let frame = egui::Frame::new()
            .fill(p.window)
            .stroke(egui::Stroke::new(1.0, p.line))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(12, 8));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (area, _) =
                    ui.allocate_exact_size(egui::vec2(32.0, 36.0), egui::Sense::hover());
                let picture = holder
                    .program
                    .as_deref()
                    .and_then(|path| self.file_icon(ui, path, false, None, 28.0));
                match picture {
                    Some(texture) => {
                        crate::icons::paint(ui, &texture, area.center(), 28.0, 1.0);
                    }
                    None => {
                        ui.painter().text(
                            area.center(),
                            egui::Align2::CENTER_CENTER,
                            icon::APP,
                            egui::FontId::proportional(24.0),
                            p.muted,
                        );
                    }
                }
                ui.add_space(4.0);
                // Buttons are placed first so a long name gives way to them.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if holder.protected {
                        let note = "Part of Windows or Tern";
                        ui.label(egui::RichText::new(note).small().color(p.muted));
                    } else {
                        let force = egui::RichText::new("Force quit").color(p.bad);
                        if ui
                            .add(egui::Button::new(force).frame_when_inactive(false))
                            .clicked()
                        {
                            let question = format!(
                                "Force {} to quit? Anything unsaved in it is lost.",
                                holder.name
                            );
                            if tern_win::shell::confirm(self.owner, &question) {
                                if let Err(err) = holders::end(holder.id) {
                                    self.message =
                                        Some(format!("Could not end it: {}", err.message()));
                                }
                                again = true;
                            }
                        }
                        if holder.closable && ui.button("Close").clicked() {
                            holders::close(holder.id);
                            again = true;
                        }
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(egui::Label::new(&holder.name).truncate());
                        let id = format!("Process {}", holder.id);
                        ui.label(egui::RichText::new(id).small().color(p.muted));
                    });
                });
            });
        });
        again
    }

    fn holders_dialog(
        &mut self,
        ui: &mut Ui,
        paths: &[PathBuf],
        found: &mut Option<Result<Found, String>>,
        looking: &mut Option<Receiver<Result<Found, String>>>,
        after_delete: bool,
    ) -> bool {
        if let Some(Ok(result)) = looking.as_ref().map(Receiver::try_recv) {
            *found = Some(result);
            *looking = None;
        }
        let p = palette(ui.ctx());
        let mut again = false;
        Self::holders_header(ui, paths, after_delete);
        ui.add_space(12.0);
        match found {
            None => {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.add(egui::Spinner::new().size(28.0).color(p.accent));
                    ui.label(egui::RichText::new("Looking…").color(p.muted));
                    ui.add_space(24.0);
                });
            }
            Some(Err(err)) => {
                Self::nothing_listed(ui, icon::INFO, p.bad, "Windows couldn't tell", err);
            }
            Some(Ok(result)) => {
                if !result.stuck.is_empty() {
                    let note = "Windows won't say what by. Antivirus or a driver is likely; \
                                try again shortly, or restart.";
                    Self::nothing_listed(ui, icon::LOCK, p.bad, "Something has this locked", note);
                    ui.label(egui::RichText::new("Locked:").small().color(p.muted));
                    for path in &result.stuck {
                        let text = egui::RichText::new(path.display().to_string()).small();
                        ui.add(egui::Label::new(text).truncate())
                            .on_hover_text(path.display().to_string());
                    }
                } else if result.holders.is_empty() {
                    let note = "Programs running as administrator may not be detected.";
                    let title = "No program is using this";
                    Self::nothing_listed(ui, icon::KEPT, p.good, title, note);
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for holder in &result.holders {
                                again |= self.holder_row(ui, holder);
                            }
                        });
                }
                if result.partial {
                    let note = "Some folders inside couldn't be read, so they weren't checked.";
                    ui.label(egui::RichText::new(note).small().color(p.muted));
                }
            }
        }
        ui.add_space(12.0);
        let mut done = false;
        ui.horizontal(|ui| {
            again |= ui
                .add_enabled(looking.is_none(), egui::Button::new("Look again"))
                .clicked();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = egui::RichText::new("Done").color(p.window);
                let button = egui::Button::new(label)
                    .fill(p.accent)
                    .min_size(egui::vec2(88.0, 0.0));
                done = ui.add(button).clicked();
            });
        });
        if again && looking.is_none() {
            *found = None;
            *looking = Some(look(paths.to_vec(), ui.ctx().clone()));
        }
        !done
    }

    pub fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut open = true;
        let response = egui::Modal::new(egui::Id::unique("tern-dialog")).show(ctx, |ui| {
            ui.set_width(520.0);
            match &mut dialog {
                Dialog::Rename {
                    rule,
                    chosen,
                    others,
                } => {
                    ui.heading("Rename many");
                    ui.add_space(8.0);
                    let planned = plan(rule, chosen, others);
                    let (apply, cancel) = Self::rename_dialog(ui, rule, &planned);
                    if apply {
                        self.apply_rename(&planned, ui.ctx());
                    }
                    open = !(apply || cancel);
                }
                Dialog::Holders {
                    paths,
                    found,
                    looking,
                    after_delete,
                } => open = self.holders_dialog(ui, paths, found, looking, *after_delete),
            }
        });
        if open && !response.should_close() {
            self.dialog = Some(dialog);
        }
    }
}
