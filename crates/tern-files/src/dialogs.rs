//! Rename many files at once, and "Who's using this?".

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use tern_core::rename::{Case, Planned, Rule, plan};
use tern_ui::palette;
use tern_win::holders::{self, Holder};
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
        found: Option<Result<Vec<Holder>, String>>,
        looking: Option<Receiver<Result<Vec<Holder>, String>>>,
    },
}

fn look(paths: Vec<PathBuf>, ctx: egui::Context) -> Receiver<Result<Vec<Holder>, String>> {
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
        });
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

    pub fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let title = match dialog {
            Dialog::Rename { .. } => "Rename many",
            Dialog::Holders { .. } => "Who's using this?",
        };
        let mut open = true;
        let response = egui::Modal::new(egui::Id::unique("tern-dialog")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading(title);
            ui.add_space(8.0);
            match &mut dialog {
                Dialog::Rename {
                    rule,
                    chosen,
                    others,
                } => {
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
                } => {
                    if let Some(Ok(result)) = looking.as_ref().map(Receiver::try_recv) {
                        *found = Some(result);
                        *looking = None;
                    }
                    let p = palette(ui.ctx());
                    let mut again = false;
                    match found {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Looking…");
                            });
                        }
                        Some(Err(err)) => {
                            ui.label(format!("Windows couldn't tell: {err}"));
                        }
                        Some(Ok(list)) if list.is_empty() => {
                            ui.label("No program has this open.");
                            let note = "Folders open in a program without any file open \
                                        aren't detected.";
                            ui.label(egui::RichText::new(note).small().color(p.muted));
                        }
                        Some(Ok(list)) => {
                            for holder in list.iter() {
                                ui.horizontal(|ui| {
                                    ui.label(&holder.name);
                                    let id = format!("process {}", holder.id);
                                    ui.label(egui::RichText::new(id).small().color(p.muted));
                                    if holder.protected {
                                        let note = "part of Windows or Tern";
                                        ui.label(egui::RichText::new(note).small().color(p.muted));
                                        return;
                                    }
                                    if ui.button("Close").clicked() {
                                        holders::close(holder.id);
                                        again = true;
                                    }
                                    let force = egui::RichText::new("Force quit").color(p.bad);
                                    let question = format!(
                                        "Force {} to quit? Anything unsaved in it is lost.",
                                        holder.name
                                    );
                                    if ui.button(force).clicked()
                                        && tern_win::shell::confirm(self.owner, &question)
                                    {
                                        if let Err(err) = holders::end(holder.id) {
                                            self.message = Some(format!(
                                                "Could not end it: {}",
                                                err.message()
                                            ));
                                        }
                                        again = true;
                                    }
                                });
                            }
                        }
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        again |= ui.button("Look again").clicked();
                        open = !ui.button("Done").clicked();
                    });
                    if again && looking.is_none() {
                        *found = None;
                        *looking = Some(look(paths.clone(), ui.ctx().clone()));
                    }
                }
            }
        });
        if open && !response.should_close() {
            self.dialog = Some(dialog);
        }
    }
}
