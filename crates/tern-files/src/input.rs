//! Keyboard and extra mouse buttons, matching Explorer's keys.

use std::time::{Duration, Instant};

use eframe::egui::{self, Event, Key, Modifiers, PointerButton};

use crate::{Files, Page};

/// Rows moved by Page Up and Page Down.
const PAGE: isize = 15;

impl Files {
    fn step(&mut self, step: isize, shift: bool) {
        self.selection.step(&self.shown, step, shift);
        self.scroll_to_selected = true;
    }

    /// Typing a name jumps to it. Repeating one letter cycles through matches.
    fn jump_to(&mut self, typed: &str) {
        if self.typed.1.elapsed() > Duration::from_millis(900) {
            self.typed.0.clear();
        }
        self.typed.1 = Instant::now();
        self.typed.0.push_str(&typed.to_lowercase());

        let first = self.typed.0.chars().next();
        let repeated = self.typed.0.chars().all(|c| Some(c) == first);
        let needle = match first {
            Some(c) if repeated => c.to_string(),
            _ => self.typed.0.clone(),
        };
        let at = self
            .selection
            .lead()
            .and_then(|l| self.shown.iter().position(|&i| i == l));
        // A repeated letter moves on; a longer word may stay where it is.
        let start = at.map_or(0, |a| a + usize::from(repeated));
        let found = (0..self.shown.len())
            .map(|i| self.shown[(start + i) % self.shown.len()])
            .find(|&i| self.entries[i].key.starts_with(&needle));
        if let Some(index) = found {
            self.selection.only(index);
            self.scroll_to_selected = true;
        }
    }

    pub fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() {
            return;
        }
        if self.peek.is_some() {
            return self.peek_keys(ctx);
        }
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let (events, modifiers, mouse_back, mouse_forward) = ctx.input(|i| {
            (
                i.events.clone(),
                i.modifiers,
                i.pointer.button_pressed(PointerButton::Extra1),
                i.pointer.button_pressed(PointerButton::Extra2),
            )
        });
        let modifiers_before = std::mem::replace(&mut self.modifiers_before, modifiers);

        if mouse_back || pressed(Modifiers::ALT, Key::ArrowLeft) {
            self.go_back(ctx);
        }
        if mouse_forward || pressed(Modifiers::ALT, Key::ArrowRight) {
            self.go_forward(ctx);
        }
        if pressed(Modifiers::ALT, Key::ArrowUp) {
            self.up(ctx);
        }
        if pressed(Modifiers::COMMAND, Key::L) || pressed(Modifiers::ALT, Key::D) {
            self.edit_path();
        }
        if pressed(Modifiers::NONE, Key::F4) {
            self.show_history();
        }
        if pressed(Modifiers::NONE, Key::F5) {
            self.refresh(ctx);
        }
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::T) {
            self.reopen_tab(ctx);
        }
        if pressed(Modifiers::COMMAND, Key::T) {
            self.new_tab(crate::HOME.into(), true, ctx);
        }
        if pressed(Modifiers::COMMAND, Key::W) {
            self.close_tab(self.active, ctx);
        }
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab) {
            self.cycle_tab(-1, ctx);
        }
        if pressed(Modifiers::COMMAND, Key::Tab) {
            self.cycle_tab(1, ctx);
        }
        if pressed(Modifiers::ALT, Key::P) {
            self.settings.preview = !self.settings.preview;
            self.save_settings();
        }
        if self.page() == Page::Search && pressed(Modifiers::NONE, Key::Escape) {
            self.clear_search(ctx);
        }
        // Leave the other keys alone while a text box has focus.
        if ctx.egui_wants_keyboard_input() || self.renaming.is_some() {
            return;
        }

        // Ctrl+Shift+C first: the UI library also reports it as "copy".
        let copy_path = events.iter().any(|e| matches!(e, Event::Copy)) && modifiers.shift;
        if copy_path {
            self.copy_paths(ctx);
        }

        // Modifiers as they were when each key arrived, not as they are now.
        let mut held = modifiers_before;
        for event in &events {
            match event {
                Event::ModifiersChanged(now) => held = *now,
                Event::Copy if !copy_path => self.copy(false),
                // The UI library reports Shift+Delete as "cut".
                Event::Cut if held.shift && !held.command => self.delete(true, ctx),
                Event::Cut => self.copy(true),
                // It also reports nothing when Ctrl+V finds files rather than
                // text, so paste is taken from the key coming back up.
                Event::Key {
                    key: Key::V,
                    pressed: false,
                    ..
                } if held.command || modifiers_before.command => self.paste(ctx),
                // Space looks at the file, unless it is part of a name being typed.
                Event::Text(text)
                    if text == " "
                        && (self.typed.0.is_empty()
                            || self.typed.1.elapsed() > Duration::from_millis(900)) =>
                {
                    self.toggle_peek()
                }
                Event::Text(text) if !held.command && !held.alt => self.jump_to(text),
                _ => {}
            }
        }

        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
            || pressed(Modifiers::COMMAND, Key::Y)
        {
            self.redo(ctx);
        }
        if pressed(Modifiers::COMMAND, Key::Z) {
            self.undo(ctx);
        }
        if pressed(Modifiers::ALT, Key::Enter) {
            let chosen = self.selected_paths();
            if let [one] = chosen.as_slice() {
                tern_win::shell::properties(self.owner, one);
            }
        }
        if pressed(Modifiers::SHIFT, Key::F10) {
            self.more_options(self.selection.is_empty(), ctx);
        }
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::N) {
            self.create(true, ctx);
        }
        if pressed(Modifiers::COMMAND, Key::N) {
            let here = self.dir.clone();
            self.new_window(&here);
        }
        if pressed(Modifiers::COMMAND, Key::A) {
            self.selection.all(&self.shown);
        }
        if pressed(Modifiers::NONE, Key::Delete) {
            self.delete(false, ctx);
        }
        if pressed(Modifiers::NONE, Key::F2) {
            self.start_rename();
        }
        if pressed(Modifiers::NONE, Key::Escape) {
            self.selection.clear();
        }
        if pressed(Modifiers::NONE, Key::Backspace) {
            self.up(ctx);
        }
        for (n, key) in [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
        ]
        .into_iter()
        .enumerate()
        {
            if pressed(Modifiers::COMMAND | Modifiers::SHIFT, key) {
                self.set_view(n);
            }
        }
        // In a grid, up and down move a row and left and right one item.
        let row = if self.settings.view == 0 && self.page() != Page::Gallery {
            1
        } else {
            self.columns_across as isize
        };
        if row > 1 && pressed(Modifiers::NONE, Key::ArrowRight) {
            self.step(1, modifiers.shift);
        }
        if row > 1 && pressed(Modifiers::NONE, Key::ArrowLeft) {
            self.step(-1, modifiers.shift);
        }
        for (key, step) in [
            (Key::ArrowDown, row),
            (Key::ArrowUp, -row),
            (Key::PageDown, PAGE),
            (Key::PageUp, -PAGE),
            (Key::End, isize::MAX),
            (Key::Home, isize::MIN + 1),
        ] {
            if pressed(Modifiers::SHIFT, key) {
                self.step(step, true);
            } else if pressed(Modifiers::NONE, key) {
                // `consume_key` accepts extra Shift, so read it from the frame.
                self.step(step, modifiers.shift);
            }
        }
        if pressed(Modifiers::NONE, Key::Enter)
            && let Some(index) = self.selection.lead()
        {
            self.open(index, ctx);
        }
    }
}
