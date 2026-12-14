//! Finds out what stops working on Windows when Explorer is not the shell.
//!
//! Start it normally in the test account: it records a baseline, then makes itself
//! the shell for the next sign-in only.

#![windows_subsystem = "windows"]

mod checks;

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};

use checks::Outcome;
use eframe::egui;
use tern_ui::palette;

const TEST_USER: &str = "terntest";
const REPORT_DIR: &str = "C:\\Users\\Public\\TernTest";
const WINLOGON: &str = "HKCU\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon";

/// Things only a person can judge. Win+E comes last because it can bring Explorer back.
const BY_HAND: [&str; 8] = [
    "Volume keys change the volume",
    "Alt+Tab switches windows",
    "Win+V shows clipboard history",
    "Win+Shift+S takes a screenshot",
    "Win+A shows quick settings",
    "File open dialog works (button below)",
    "Win key opens Start",
    "Win+E opens a file window",
];

fn hidden(program: &str, args: &[&str]) -> std::io::Result<bool> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    Ok(status.success())
}

fn set_shell() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let value = format!("{} --shell", exe.display());
    let args = [
        "add", WINLOGON, "/v", "Shell", "/t", "REG_SZ", "/d", &value, "/f",
    ];
    match hidden("reg.exe", &args) {
        Ok(true) => Ok(()),
        Ok(false) => Err("Windows refused to change the shell setting".into()),
        Err(err) => Err(err.to_string()),
    }
}

/// True when no per-user shell setting is left behind.
fn clear_shell() -> bool {
    let query = ["query", WINLOGON, "/v", "Shell"];
    let _ = hidden("reg.exe", &["delete", WINLOGON, "/v", "Shell", "/f"]);
    matches!(hidden("reg.exe", &query), Ok(false))
}

struct Probe {
    as_shell: bool,
    outcomes: Vec<Outcome>,
    running: Option<Receiver<Outcome>>,
    finished: bool,
    answers: [Option<bool>; BY_HAND.len()],
    note: Option<String>,
}

impl Probe {
    fn new(as_shell: bool) -> Self {
        let mut probe = Self {
            as_shell,
            outcomes: Vec::new(),
            running: None,
            finished: false,
            answers: [None; BY_HAND.len()],
            note: None,
        };
        if as_shell && !clear_shell() {
            probe.note = Some(
                "Could not undo the shell setting. Run cleanup before using this account again."
                    .into(),
            );
        }
        probe
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            checks::run_all(|outcome| {
                // Fails only if the window was closed mid-run.
                let _ = tx.send(outcome);
                ctx.request_repaint();
            });
            drop(tx);
            ctx.request_repaint();
        });
        self.outcomes.clear();
        self.finished = false;
        self.running = Some(rx);
    }

    fn receive(&mut self) {
        let Some(rx) = &self.running else { return };
        loop {
            match rx.try_recv() {
                Ok(outcome) => self.outcomes.push(outcome),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        self.running = None;
        self.finished = true;
        self.save();
    }

    fn save(&mut self) {
        let mut text = String::new();
        for o in &self.outcomes {
            let mark = if o.ok { "OK    " } else { "BROKEN" };
            text.push_str(&format!("{mark} {}: {}\n", o.name, o.detail));
        }
        if self.as_shell {
            text.push('\n');
            for (check, answer) in BY_HAND.iter().zip(self.answers) {
                let mark = match answer {
                    Some(true) => "OK    ",
                    Some(false) => "BROKEN",
                    None => "-     ",
                };
                text.push_str(&format!("{mark} {check}\n"));
            }
        }
        let name = if self.as_shell {
            "noshell.txt"
        } else {
            "baseline.txt"
        };
        let path = PathBuf::from(REPORT_DIR).join(name);
        if let Err(err) = std::fs::write(&path, text) {
            self.note = Some(format!("Could not save {}: {err}", path.display()));
        }
    }

    fn results(&self, ui: &mut egui::Ui) {
        let p = palette(ui.ctx());
        egui::Grid::new("results")
            .num_columns(3)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                for o in &self.outcomes {
                    let (mark, color) = if o.ok {
                        ("Works", p.good)
                    } else {
                        ("Broken", p.bad)
                    };
                    ui.label(egui::RichText::new(mark).color(color));
                    ui.label(o.name);
                    ui.label(egui::RichText::new(&o.detail).small().color(p.muted));
                    ui.end_row();
                }
            });
        if self.running.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking. Windows will open and close by themselves.");
            });
        }
    }

    fn by_hand(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui.ctx());
        ui.add_space(12.0);
        ui.heading("Now try these yourself, top to bottom");
        let mut changed = false;
        egui::Grid::new("by_hand")
            .num_columns(3)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for (check, answer) in BY_HAND.iter().zip(&mut self.answers) {
                    for (value, label, color) in [(true, "Works", p.good), (false, "Broken", p.bad)]
                    {
                        let chosen = *answer == Some(value);
                        let text = egui::RichText::new(label);
                        let button = if chosen {
                            egui::Button::new(text.color(p.window)).fill(color)
                        } else {
                            egui::Button::new(text)
                        };
                        if ui.add(button).clicked() {
                            *answer = Some(value);
                            changed = true;
                        }
                    }
                    ui.label(*check);
                    ui.end_row();
                }
            });
        if ui.button("Open a file dialog").clicked() {
            // Blocks this window until the dialog closes, which is what we want here.
            rfd::FileDialog::new().pick_file();
        }
        if changed {
            self.save();
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.as_shell {
            ui.heading("Tern is the shell right now");
            ui.label("No Explorer. Your next sign-in goes back to normal on its own.");
        } else {
            ui.heading("Tern shell test");
            ui.label("Step 1 records how things behave with Explorer. Step 2 takes it away once.");
        }
        ui.add_space(8.0);
        if let Some(note) = &self.note {
            ui.label(egui::RichText::new(note).color(palette(&ctx).bad));
        }
        self.results(ui);
        if self.as_shell && self.finished {
            self.by_hand(ui);
        }
    }

    /// The one next step for the current state.
    fn action(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui.ctx());
        let primary = |label: &str| {
            let text = egui::RichText::new(label).color(p.window);
            egui::Button::new(text)
                .fill(p.accent)
                .min_size(egui::vec2(240.0, 36.0))
        };
        if self.as_shell {
            if ui.add(primary("Finished, sign out")).clicked() {
                self.save();
                if !matches!(hidden("shutdown.exe", &["/l"]), Ok(true)) {
                    self.note = Some("Sign out failed. Press Ctrl+Alt+Del instead.".into());
                }
            }
        } else if self.running.is_some() {
            ui.add_enabled(false, primary("Recording…"));
        } else if !self.finished {
            if ui.add(primary("Record the baseline")).clicked() {
                self.start(ui.ctx());
            }
        } else if ui
            .add(primary("Make Tern the shell and sign out"))
            .clicked()
        {
            match set_shell() {
                Ok(()) if matches!(hidden("shutdown.exe", &["/l"]), Ok(true)) => {}
                Ok(()) => self.note = Some("Now sign out, then sign back in.".into()),
                Err(err) => self.note = Some(err),
            }
        }
    }
}

impl eframe::App for Probe {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive();
        let p = palette(ui.ctx());
        let bar = egui::Frame::new()
            .fill(p.surface)
            .inner_margin(egui::Margin::symmetric(20, 12));
        egui::Panel::bottom("action")
            .show_separator_line(false)
            .frame(bar)
            .show(ui, |ui| self.action(ui));
        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(20)
                        .show(ui, |ui| self.body(ui));
                });
        });
    }
}

fn main() -> eframe::Result {
    let user = std::env::var("USERNAME").unwrap_or_default();
    // Never let this change the shell of a real account.
    if !user.eq_ignore_ascii_case(TEST_USER) {
        rfd::MessageDialog::new()
            .set_title("Tern shell test")
            .set_description(format!("This only runs in the {TEST_USER} account."))
            .show();
        return Ok(());
    }
    let as_shell = std::env::args().any(|a| a == "--shell");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([780.0, 760.0])
            .with_icon(tern_ui::app_icon()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Tern shell test",
        options,
        Box::new(move |cc| {
            tern_ui::install(&cc.egui_ctx);
            let mut probe = Probe::new(as_shell);
            if as_shell {
                probe.start(&cc.egui_ctx);
            }
            Ok(Box::new(probe))
        }),
    )
}
