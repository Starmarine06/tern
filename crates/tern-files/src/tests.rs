//! Drives the real window contents headlessly: clicks and key presses.

use std::fs;
use std::time::Duration;

use eframe::egui::{self, Context, Key, Modifiers};
use egui_kittest::{Harness, kittest::Queryable};
use tern_core::SortBy;

use crate::settings::Settings;
use crate::{Files, GALLERY, HOME, Page, SETTINGS};

fn settle(harness: &mut Harness<'_, (bool, Files)>) {
    // The Recycle Bin can take seconds to list when it holds a lot.
    for _ in 0..2000 {
        harness.step();
        if harness.state().1.loading.is_none() {
            harness.step();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("folder never finished loading");
}

#[test]
fn clicking_and_keys_move_between_folders() {
    let root = std::env::temp_dir().join(format!("tern-ui-test-{}", std::process::id()));
    fs::create_dir_all(root.join("photos")).unwrap();
    fs::write(root.join("notes.txt"), "hi").unwrap();

    let mut harness = Harness::builder()
        .with_size([1000.0, 600.0])
        .build_ui_state(
            |ui, (installed, app): &mut (bool, Files)| {
                // Fonts apply from the next frame, so the first one only installs them.
                if std::mem::replace(installed, true) {
                    app.show(ui);
                } else {
                    tern_ui::install(ui.ctx());
                }
            },
            (
                false,
                Files::new(root.clone(), Settings::default(), None, &Context::default()),
            ),
        );
    settle(&mut harness);
    assert_eq!(harness.state().1.shown.len(), 2);

    harness.get_by_label("photos").click();
    harness.step();
    harness.key_press(Key::Enter);
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root.join("photos"));

    harness.get_by_label("Back").click();
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root);

    harness.get_by_label("Forward").click();
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root.join("photos"));

    harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root);

    harness.get_by_label("Size").click();
    harness.step();
    assert_eq!(harness.state().1.sort_by, SortBy::Size);

    fs::remove_dir_all(&root).unwrap();
}

fn open_in(root: &std::path::Path) -> Harness<'static, (bool, Files)> {
    let mut files = Files::new(
        root.to_path_buf(),
        Settings::default(),
        None,
        &Context::default(),
    );
    files.quiet = true;
    let mut harness = Harness::builder()
        .with_size([1000.0, 600.0])
        .build_ui_state(
            |ui, (installed, app): &mut (bool, Files)| {
                if std::mem::replace(installed, true) {
                    app.show(ui);
                } else {
                    tern_ui::install(ui.ctx());
                }
            },
            (false, files),
        );
    settle(&mut harness);
    harness
}

/// Steps until the folder on disk and then the window catch up.
fn wait_for(harness: &mut Harness<'_, (bool, Files)>, done: impl Fn(&Files) -> bool) {
    for _ in 0..600 {
        harness.step();
        if done(&harness.state().1) {
            harness.step();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!(
        "the change never showed up: {:?}",
        harness.state().1.message
    );
}

#[test]
fn space_opens_the_quick_look_and_arrows_move_through_it() {
    let root = std::env::temp_dir().join(format!("tern-ui-peek-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.txt"), "one\ntwo").unwrap();
    fs::write(root.join("b.lnk"), "x").unwrap();
    let mut harness = open_in(&root);

    harness.key_press(Key::ArrowDown);
    harness.step();
    let first = harness.state().1.selection.lead();
    harness.event(egui::Event::Text(" ".into()));
    harness.step();
    assert!(harness.state().1.peek.is_some());
    // The text is read on another thread.
    wait_for(&mut harness, |f| f.peek.is_some());
    harness.get_by_label("Close");

    harness.key_press(Key::ArrowRight);
    harness.step();
    harness.step();
    assert_ne!(harness.state().1.selection.lead(), first);
    // A shortcut is named without its ending.
    harness.get_by_label("b");

    harness.key_press(Key::Escape);
    harness.step();
    harness.step();
    assert!(harness.state().1.peek.is_none());
    fs::remove_dir_all(&root).unwrap();
}

fn names(files: &Files) -> Vec<&str> {
    files
        .shown
        .iter()
        .map(|&i| files.entries[i].name.as_str())
        .collect()
}

#[test]
fn creates_renames_and_deletes_from_the_keyboard() {
    let root = std::env::temp_dir().join(format!("tern-ui-ops-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("keep.txt"), "k").unwrap();
    let mut harness = open_in(&root);

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::N);
    wait_for(&mut harness, |f| f.renaming.is_some());
    assert!(root.join("New folder").is_dir());

    // Type over the selected name and press Enter.
    harness.step();
    harness.event(egui::Event::Text("Photos".into()));
    harness.step();
    harness.key_press(Key::Enter);
    wait_for(&mut harness, |f| names(f) == ["Photos", "keep.txt"]);
    assert!(root.join("Photos").is_dir());

    // Something another program creates appears without a manual refresh.
    fs::write(root.join("outside.txt"), "o").unwrap();
    wait_for(&mut harness, |f| names(f).contains(&"outside.txt"));

    harness.get_by_label("outside.txt").click();
    harness.step();
    harness.key_press(Key::Delete);
    wait_for(&mut harness, |f| !names(f).contains(&"outside.txt"));
    assert!(!root.join("outside.txt").exists());
    assert!(root.join("keep.txt").exists());

    // Shift+Delete arrives as "cut" and must remove the file for good.
    fs::write(root.join("junk.txt"), "j").unwrap();
    wait_for(&mut harness, |f| names(f).contains(&"junk.txt"));
    harness.get_by_label("junk.txt").click();
    harness.step();
    harness.event_modifiers(egui::Event::Cut, Modifiers::SHIFT);
    wait_for(&mut harness, |f| !names(f).contains(&"junk.txt"));
    assert!(!root.join("junk.txt").exists());

    // A filtered-out row must drop out of the selection before any command.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.step();
    assert_eq!(harness.state().1.selected_paths().len(), 2);
    let files = &mut harness.state_mut().1;
    let other = files
        .entries
        .iter()
        .position(|e| e.name != "keep.txt")
        .unwrap();
    files.entries[other].hidden = true;
    files.refresh_view();
    assert_eq!(files.selected_paths(), [root.join("keep.txt")]);

    fs::remove_dir_all(&root).unwrap();
}

/// Uses the real clipboard, so it only runs when asked.
#[test]
#[ignore = "overwrites the clipboard"]
fn copies_and_pastes_with_the_keyboard() {
    let root = std::env::temp_dir().join(format!("tern-ui-paste-{}", std::process::id()));
    fs::create_dir_all(root.join("target")).unwrap();
    fs::write(root.join("doc.txt"), "d").unwrap();
    let mut harness = open_in(&root);
    let paste = |harness: &mut Harness<'_, (bool, Files)>| {
        let release = egui::Event::Key {
            key: Key::V,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        harness.event_modifiers(release, Modifiers::COMMAND);
        harness.step();
    };

    harness.get_by_label("doc.txt").click();
    harness.step();
    harness.event(egui::Event::Cut);
    harness.step();
    harness.get_by_label("target").click();
    harness.step();
    harness.key_press(Key::Enter);
    settle(&mut harness);
    // Something already there, so "selected" has to mean the pasted file.
    fs::write(root.join("target/other.txt"), "o").unwrap();
    wait_for(&mut harness, |f| names(f) == ["other.txt"]);
    paste(&mut harness);
    wait_for(&mut harness, |f| names(f) == ["doc.txt", "other.txt"]);
    assert!(root.join("target/doc.txt").exists() && !root.join("doc.txt").exists());
    wait_for(&mut harness, |f| {
        f.selected_paths() == [f.dir.join("doc.txt")]
    });

    // Pasting a copy beside itself selects the new "- Copy" file, not the original.
    harness.event(egui::Event::Copy);
    harness.step();
    paste(&mut harness);
    wait_for(&mut harness, |f| {
        let chosen = f.selected_paths();
        f.busy == 0 && chosen.len() == 1 && chosen[0] != f.dir.join("doc.txt")
    });

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn undo_and_redo_from_the_keyboard() {
    let root = std::env::temp_dir().join(format!("tern-ui-undo-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.txt"), "a").unwrap();
    let mut harness = open_in(&root);

    harness.get_by_label("a.txt").click();
    harness.step();
    harness.key_press(Key::Delete);
    wait_for(&mut harness, |f| f.busy == 0 && f.shown.is_empty());

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    wait_for(&mut harness, |f| f.busy == 0 && names(f) == ["a.txt"]);
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "a");
    wait_for(&mut harness, |f| f.selection.len() == 1);

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Y);
    wait_for(&mut harness, |f| f.busy == 0 && f.shown.is_empty());
    assert!(!root.join("a.txt").exists());

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    wait_for(&mut harness, |f| f.busy == 0 && names(f) == ["a.txt"]);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn dragging_selects_from_blank_space_and_carries_files_by_name() {
    let root = std::env::temp_dir().join(format!("tern-ui-band-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(root.join(name), "x").unwrap();
    }
    let mut harness = open_in(&root);
    let first = harness.get_by_label("a.txt").rect();
    let second = harness.get_by_label("b.txt").rect();

    // Start well to the right of the name and sweep down over two rows.
    harness.drag_at(egui::pos2(first.right() - 120.0, first.center().y));
    harness.step();
    harness.hover_at(egui::pos2(second.right() - 200.0, second.center().y));
    harness.step();
    harness.step();
    harness.drop_at(egui::pos2(second.right() - 200.0, second.center().y));
    harness.step();
    let files = &harness.state().1;
    assert_eq!(
        files.selected_paths(),
        [root.join("a.txt"), root.join("b.txt")]
    );
    assert!(files.band.is_none() && files.dragged.is_empty());

    // Start in the empty space under the files and sweep up over two of them.
    let third = harness.get_by_label("c.txt").rect();
    let blank = egui::pos2(third.right() - 200.0, third.bottom() + 120.0);
    harness.drag_at(blank);
    harness.step();
    for y in [third.bottom() + 40.0, third.center().y, second.center().y] {
        harness.hover_at(egui::pos2(blank.x - 40.0, y));
        harness.step();
    }
    harness.drop_at(egui::pos2(blank.x - 40.0, second.center().y));
    harness.step();
    harness.step();
    let chosen = harness.state().1.selected_paths();
    assert_eq!(chosen, [root.join("b.txt"), root.join("c.txt")]);

    harness.get_by_label("a.txt").click();
    harness.step();
    harness.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    harness.step();

    // Dragging a selected file by its name takes the whole selection along.
    let from = egui::pos2(first.left() + 60.0, first.center().y);
    harness.drag_at(from);
    harness.step();
    harness.hover_at(from + egui::vec2(40.0, 60.0));
    harness.step();
    harness.step();
    assert_eq!(
        harness.state().1.dragged,
        [root.join("a.txt"), root.join("b.txt")]
    );
    fs::remove_dir_all(&root).unwrap();
}

/// What the drop target hands over, including a folder big enough for the fast copier.
#[test]
fn drops_move_or_copy_select_and_undo() {
    let root = std::env::temp_dir().join(format!("tern-ui-drop-{}", std::process::id()));
    let (from, to) = (root.join("from"), root.join("to"));
    fs::create_dir_all(from.join("many")).unwrap();
    fs::create_dir_all(&to).unwrap();
    for i in 0..100 {
        fs::write(from.join(format!("many/{i}.txt")), "m").unwrap();
    }
    fs::write(from.join("one.txt"), "1").unwrap();
    let mut harness = open_in(&to);
    let drop = |harness: &mut Harness<'_, (bool, Files)>, name: &str, copy: bool| {
        let dropped = tern_win::dnd::Dropped {
            items: vec![from.join(name)],
            into: to.clone(),
            copy,
            ask: false,
        };
        harness
            .state_mut()
            .1
            .board
            .lock()
            .unwrap()
            .dropped
            .push(dropped);
    };

    drop(&mut harness, "many", true);
    wait_for(&mut harness, |f| f.busy == 0 && names(f) == ["many"]);
    wait_for(&mut harness, |f| f.selection.len() == 1);
    assert_eq!(fs::read_dir(to.join("many")).unwrap().count(), 100);
    assert!(from.join("many").exists());

    drop(&mut harness, "one.txt", false);
    wait_for(&mut harness, |f| {
        f.busy == 0 && names(f) == ["many", "one.txt"]
    });
    assert!(!from.join("one.txt").exists());

    for _ in 0..2 {
        harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        wait_for(&mut harness, |f| f.busy == 0);
    }
    wait_for(&mut harness, |f| f.shown.is_empty());
    assert!(from.join("one.txt").exists() && from.join("many").exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn our_menu_opens_acts_and_closes_and_every_page_draws() {
    let root = std::env::temp_dir().join(format!("tern-ui-menu-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.txt"), "preview me").unwrap();
    let mut harness = open_in(&root);

    harness.get_by_label("a.txt").click_secondary();
    harness.step();
    harness.step();
    assert!(harness.state().1.popup.is_some());
    harness.get_by_label("Copy as path");
    harness.get_by_label("Delete selection").click();
    wait_for(&mut harness, |f| f.busy == 0 && f.shown.is_empty());
    assert!(harness.state().1.popup.is_none());

    for (label, page) in [
        ("Gallery", Page::Gallery),
        ("Settings", Page::Settings),
        ("Home", Page::Home),
    ] {
        harness.get_by_label(label).click();
        settle(&mut harness);
        assert_eq!(harness.state().1.page(), page);
    }
    assert!(harness.state().1.folder().is_none());
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::N);
    harness.step();
    assert_eq!(harness.state().1.busy, 0, "nothing can be created on Home");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::T);
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
    settle(&mut harness);
    assert_eq!(harness.state().1.tabs.len(), 2, "the closed tab came back");

    harness.get_by_label("Settings").click();
    settle(&mut harness);
    // The accent is the dock's until the window stops following its theme.
    harness.get_by_label("Use the dock's theme").click();
    harness.step();
    assert!(!harness.state().1.settings.follow_dock);
    harness.get_by_label("Rose accent").click();
    harness.step();
    assert_eq!(harness.state().1.settings.accent, 3);

    for dir in [HOME, GALLERY, SETTINGS] {
        assert!(!std::path::Path::new(dir).exists());
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn typing_in_the_search_box_finds_files_below_and_escape_returns() {
    let root = std::env::temp_dir().join(format!("tern-ui-search-{}", std::process::id()));
    fs::create_dir_all(root.join("deep/er")).unwrap();
    fs::write(root.join("top.txt"), "t").unwrap();
    fs::write(root.join("deep/er/needle.txt"), "n").unwrap();
    let mut harness = open_in(&root);
    // Never let a test index the real drives.
    harness.state_mut().1.searcher.roots = vec![root.clone()];

    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    harness.step();
    harness.step();
    harness.event(egui::Event::Text("needle".into()));
    wait_for(&mut harness, |f| {
        !f.searcher.running && f.entries.len() == 1
    });
    assert_eq!(harness.state().1.page(), Page::Search);
    assert!(
        harness.state().1.folder().is_none(),
        "no paste into results"
    );

    // A file made after indexing is still found.
    fs::write(root.join("deep/needle two.txt"), "n").unwrap();
    wait_for(&mut harness, |f| !f.searcher.running);
    for _ in 0..100 {
        harness.key_press(Key::F5);
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
        harness.step();
        if harness.state().1.entries.len() == 2 {
            break;
        }
    }
    assert_eq!(harness.state().1.entries.len(), 2);

    // Commands act on the real files, and the results follow.
    harness.key_press(Key::Enter);
    harness.step();
    let first = harness.state().1.selected_paths();
    assert_eq!(
        first.len(),
        1,
        "Enter moves from the box to the first result"
    );
    harness.key_press(Key::Delete);
    wait_for(&mut harness, |f| {
        f.busy == 0 && !f.searcher.running && f.entries.len() == 1
    });
    assert!(!first[0].exists());

    harness.key_press(Key::Escape);
    settle(&mut harness);
    wait_for(&mut harness, |f| names(f) == ["deep", "top.txt"]);
    assert_eq!(harness.state().1.page(), Page::Folder);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn tabs_keep_their_own_folder_history_and_selection() {
    let root = std::env::temp_dir().join(format!("tern-ui-tabs-{}", std::process::id()));
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("a.txt"), "a").unwrap();
    let mut harness = open_in(&root);

    harness.get_by_label("a.txt").click();
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::T);
    settle(&mut harness);
    assert_eq!(harness.state().1.tabs.len(), 2);
    assert_eq!(harness.state().1.page(), Page::Home);

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Tab);
    settle(&mut harness);
    wait_for(&mut harness, |f| f.selection.len() == 1);
    assert_eq!(harness.state().1.dir, root);
    assert_eq!(harness.state().1.selected_paths(), [root.join("a.txt")]);

    // A middle click opens the folder behind the current tab.
    harness
        .get_by_label("sub")
        .click_button(egui::PointerButton::Middle);
    harness.step();
    harness.step();
    assert_eq!(harness.state().1.tabs.len(), 3);
    assert_eq!(harness.state().1.dir, root);

    harness.get_by_label("Tab sub").click();
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root.join("sub"));
    harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab);
    settle(&mut harness);
    assert!(
        harness.state().1.back.is_empty(),
        "history belongs to its tab"
    );

    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    settle(&mut harness);
    assert_eq!(harness.state().1.tabs.len(), 1);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_zip_opens_like_a_folder_and_stays_read_only() {
    use std::io::Write;
    let root = std::env::temp_dir().join(format!("tern-ui-zip-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("pack.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    for name in ["readme.txt", "inner/deep.txt"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"zipped").unwrap();
    }
    zip.finish().unwrap();
    let mut harness = open_in(&root);

    harness.get_by_label("pack.zip").click();
    harness.step();
    harness.key_press(Key::Enter);
    settle(&mut harness);
    assert_eq!(harness.state().1.page(), Page::Zip);
    assert_eq!(names(&harness.state().1), ["inner", "readme.txt"]);
    assert!(
        harness.state().1.folder().is_none(),
        "nothing can be pasted in"
    );

    // Rename, then delete, inside the archive.
    harness.get_by_label("readme.txt").click();
    harness.step();
    harness.key_press(Key::F2);
    harness.step();
    harness.step();
    harness.event(egui::Event::Text("notes".into()));
    harness.step();
    harness.key_press(Key::Enter);
    wait_for(&mut harness, |f| {
        f.busy == 0 && names(f) == ["inner", "notes.txt"]
    });
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::N);
    wait_for(&mut harness, |f| f.busy == 0 && f.renaming.is_some());
    harness.key_press(Key::Escape);
    harness.step();
    harness.step();
    harness.get_by_label("notes.txt").click();
    harness.step();
    let taken = harness.state_mut().1.extract_selection();
    assert_eq!(fs::read_to_string(&taken[0]).unwrap(), "zipped");

    harness.state_mut().1.extract_all(&Context::default());
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root.join("pack"));
    assert!(root.join("pack/inner/deep.txt").exists());
    fs::remove_dir_all(&root).unwrap();
}

/// Uses the real Recycle Bin, restoring what it puts there.
#[test]
fn a_recycled_file_is_listed_and_restored() {
    let root = std::env::temp_dir().join(format!("tern-ui-bin-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let name = format!("tern-restore-me-{}.txt", std::process::id());
    fs::write(root.join(&name), "back again").unwrap();
    let mut harness = open_in(&root);
    harness.get_by_label(&name).click();
    harness.step();
    harness.key_press(Key::Delete);
    wait_for(&mut harness, |f| f.busy == 0 && f.shown.is_empty());

    harness.get_by_label("Recycle Bin").click();
    settle(&mut harness);
    assert_eq!(harness.state().1.page(), Page::Bin);
    let files = &mut harness.state_mut().1;
    let index = files
        .entries
        .iter()
        .position(|e| files.labels[&e.name].name == name)
        .expect("the file is in the bin");
    files.selection.only(index);
    files.restore_selection(&Context::default());
    wait_for(&mut harness, |f| f.busy == 0);
    assert_eq!(fs::read_to_string(root.join(&name)).unwrap(), "back again");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn icon_views_select_and_rename_and_search_reads_contents() {
    let root = std::env::temp_dir().join(format!("tern-ui-grid-{}", std::process::id()));
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("a.txt"), "nothing").unwrap();
    fs::write(root.join("sub/b.txt"), "the secret word").unwrap();
    let mut harness = open_in(&root);
    harness.state_mut().1.searcher.roots = vec![root.clone()];

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Num5);
    harness.step();
    harness.step();
    assert_eq!(harness.state().1.settings.view, 4);
    harness.get_by_label("a.txt").click();
    harness.step();
    harness.key_press(Key::F2);
    harness.step();
    harness.step();
    harness.event(egui::Event::Text("renamed".into()));
    harness.step();
    harness.key_press(Key::Enter);
    wait_for(&mut harness, |f| {
        f.busy == 0 && names(f).contains(&"renamed.txt")
    });

    let ctx = harness.ctx.clone();
    harness.state_mut().1.query = "content:secret word".into();
    harness.state_mut().1.query_changed(&ctx);
    wait_for(&mut harness, |f| {
        !f.searcher.running && f.entries.len() == 1
    });
    assert!(harness.state().1.entries[0].name.ends_with("b.txt"));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn refresh_spins_and_drive_space_is_reread() {
    let root = std::env::temp_dir().join(format!("tern-ui-spin-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let mut harness = open_in(&root);
    wait_for(&mut harness, |f| {
        f.drives_loading.is_some() && !f.drives.is_empty()
    });
    let first = harness.state().1.drives_read;

    std::thread::sleep(Duration::from_millis(1100));
    harness.get_by_label("Refresh").click();
    harness.step();
    assert!(harness.state().1.spun.is_some(), "the icon is turning");
    wait_for(&mut harness, |f| f.drives_read > first);
    std::thread::sleep(Duration::from_millis(700));
    wait_for(&mut harness, |f| f.spun.is_none());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_address_bar_goes_to_folders_and_runs_commands() {
    let root = std::env::temp_dir().join(format!("tern-ui-run-{}", std::process::id()));
    fs::create_dir_all(root.join("inside")).unwrap();
    let mut harness = open_in(&root);
    let typed = |harness: &mut Harness<'_, (bool, Files)>, line: &str| {
        let ctx = harness.ctx.clone();
        let files = &mut harness.state_mut().1;
        files.path_text = line.into();
        files.go_to_typed(&ctx);
    };

    // The command runs in the folder on screen.
    typed(&mut harness, "cmd /c echo hi> ran.txt");
    wait_for(&mut harness, |f| names(f).contains(&"ran.txt"));
    assert_eq!(harness.state().1.dir, root);

    typed(&mut harness, "inside");
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root.join("inside"));

    typed(&mut harness, "this pc");
    settle(&mut harness);
    assert_eq!(harness.state().1.page(), Page::Pc);

    typed(&mut harness, "no-such-program-404");
    assert!(harness.state().1.message.is_some());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_window_buttons_sit_on_the_tab_row() {
    let root = std::env::temp_dir().join(format!("tern-ui-chrome-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let mut harness = open_in(&root);
    harness.step();
    let title = format!("Tab {}", root.file_name().unwrap().to_string_lossy());
    let tab = harness.get_by_label(&title).rect();
    let close = harness.get_by_label("Close window").rect();
    assert!((tab.center().y - close.center().y).abs() < 8.0);
    assert!(
        (close.right() - 1000.0).abs() < 1.0,
        "flush with the right edge: {close:?}"
    );
    let areas = harness.state().1.chrome.lock().unwrap();
    assert!(
        areas.caption[0][2] - areas.caption[0][0] >= 80.0,
        "room to drag"
    );
    drop(areas);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn each_folder_keeps_its_own_view() {
    let root = std::env::temp_dir().join(format!("tern-ui-view-{}", std::process::id()));
    fs::create_dir_all(root.join("pics")).unwrap();
    let mut harness = open_in(&root);
    let go = |harness: &mut Harness<'_, (bool, Files)>, to: std::path::PathBuf| {
        let ctx = harness.ctx.clone();
        harness.state_mut().1.go(to, &ctx);
        settle(harness);
    };

    go(&mut harness, root.join("pics"));
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Num6);
    harness.step();
    go(&mut harness, root.clone());
    assert_eq!(
        harness.state().1.settings.view,
        0,
        "the parent is untouched"
    );
    go(&mut harness, root.join("pics"));
    assert_eq!(harness.state().1.settings.view, 5);

    harness.state_mut().1.view_everywhere();
    go(&mut harness, root.clone());
    assert_eq!(harness.state().1.settings.view, 5);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_device_folder_lists_through_the_shell_and_is_guarded() {
    let root = std::env::temp_dir().join(format!("tern-ui-device-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("photo.jpg"), "x").unwrap();
    let mut harness = open_in(&root);
    // No phone is attached, so an ordinary folder stands in for one.
    let dir = crate::special::device_dir("My phone", root.to_str().unwrap());
    let ctx = harness.ctx.clone();
    harness.state_mut().1.go(dir, &ctx);
    settle(&mut harness);
    assert_eq!(harness.state().1.page(), Page::Device);
    harness.get_by_label("Tab My phone");
    harness.get_by_label("photo.jpg").click();
    harness.step();
    harness.key_press(Key::Delete);
    harness.step();
    assert_eq!(harness.state().1.busy, 0);
    assert!(
        root.join("photo.jpg").exists(),
        "nothing is deleted on a device"
    );
    assert!(harness.state().1.folder().is_none());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn dragging_a_tab_away_tears_it_off_but_along_the_row_does_not() {
    use crate::tabs::torn;
    let tab = egui::Rect::from_min_size(egui::pos2(8.0, 6.0), egui::vec2(200.0, 32.0));
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
    assert!(
        !torn(egui::pos2(500.0, 20.0), tab, window),
        "sideways reorders"
    );
    assert!(!torn(egui::pos2(100.0, 60.0), tab, window));
    assert!(torn(egui::pos2(100.0, 200.0), tab, window));
    assert!(
        torn(egui::pos2(100.0, -30.0), tab, window),
        "above the window"
    );
    assert!(torn(egui::pos2(1200.0, 20.0), tab, window), "beside it");
}

#[test]
fn a_zip_inside_a_zip_opens_in_tern_and_up_goes_back() {
    use std::io::Write;
    let root = std::env::temp_dir().join(format!("tern-ui-nested-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let options = zip::write::SimpleFileOptions::default();
    let mut inner = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    inner.start_file("core.txt", options).unwrap();
    inner.write_all(b"deep").unwrap();
    let inner = inner.finish().unwrap().into_inner();
    let path = root.join("outer.zip");
    let mut outer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    outer.start_file("inner.zip", options).unwrap();
    outer.write_all(&inner).unwrap();
    outer.finish().unwrap();
    let mut harness = open_in(&root);

    for name in ["outer.zip", "inner.zip"] {
        harness.get_by_label(name).click();
        harness.step();
        harness.key_press(Key::Enter);
        settle(&mut harness);
        assert_eq!(harness.state().1.page(), Page::Zip, "{name}");
    }
    assert_eq!(names(&harness.state().1), ["core.txt"]);

    // Nothing is changed in the temporary copy.
    harness.get_by_label("core.txt").click();
    harness.step();
    harness.key_press(Key::Delete);
    harness.step();
    assert_eq!(harness.state().1.busy, 0);
    assert!(harness.state().1.message.is_some());

    harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, path);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn many_files_are_renamed_in_one_go_and_undone_in_one_go() {
    let root = std::env::temp_dir().join(format!("tern-ui-bulk-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    for name in ["b.txt", "a.txt"] {
        fs::write(root.join(name), name).unwrap();
    }
    let mut harness = open_in(&root);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.step();
    harness.key_press(Key::F2);
    harness.step();
    harness.step();
    harness
        .get_by_role_and_label(egui::Role::TextInput, "New name")
        .focus();
    harness.step();
    harness
        .get_by_role_and_label(egui::Role::TextInput, "New name")
        .type_text("trip ##");
    harness.step();
    harness.step();
    harness.get_by_label("Rename 2 files").click();
    wait_for(&mut harness, |f| {
        f.busy == 0 && names(f) == ["trip 01.txt", "trip 02.txt"]
    });
    assert_eq!(
        fs::read_to_string(root.join("trip 01.txt")).unwrap(),
        "a.txt"
    );
    assert!(harness.state().1.dialog.is_none());

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    wait_for(&mut harness, |f| {
        f.busy == 0 && names(f) == ["a.txt", "b.txt"]
    });
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_address_bar_suggests_completes_and_drops_down() {
    use crate::address::split_typed;
    assert_eq!(
        split_typed("C:/Users/Fl"),
        Some(("C:\\Users\\".into(), "fl".into()))
    );
    assert_eq!(split_typed("\\\\nas"), None);
    assert_eq!(split_typed("cmd"), None);

    let root = std::env::temp_dir().join(format!("tern-ui-address-{}", std::process::id()));
    fs::create_dir_all(root.join("alpha/inner")).unwrap();
    fs::create_dir_all(root.join("beta")).unwrap();
    let mut harness = open_in(&root);

    // The arrow after the current folder lists what is inside it.
    let name = root.file_name().unwrap().to_string_lossy().into_owned();
    harness.get_by_label(&format!("Folders in {name}")).click();
    wait_for(&mut harness, |f| f.address.open());
    // The list and the drop-down can take a few frames to both be drawn.
    for _ in 0..50 {
        harness.step();
        if harness.query_all_by_label("beta").count() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        harness.get_all_by_label("beta").count(),
        2,
        "in the list and the drop-down"
    );
    harness.key_press(Key::Escape);
    harness.step();

    // Type part of a name, take the suggestion with the arrow keys.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::L);
    harness.step();
    harness.step();
    harness.event(egui::Event::Text("al".into()));
    wait_for(&mut harness, |f| f.address.suggestions.len() == 1);
    harness.key_press(Key::ArrowDown);
    harness.step();
    harness.key_press(Key::Enter);
    settle(&mut harness);
    assert_eq!(harness.state().1.dir, root.join("alpha"));
    assert!(!harness.state().1.settings.typed.is_empty());

    // Tab fills the suggestion in and keeps typing.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::L);
    harness.step();
    harness.step();
    harness.event(egui::Event::Text("in".into()));
    wait_for(&mut harness, |f| !f.address.suggestions.is_empty());
    harness.key_press(Key::Tab);
    harness.step();
    assert!(harness.state().1.path_text.ends_with("inner\\"));
    assert!(harness.state().1.editing_path);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn clicking_the_address_places_the_cursor_or_selects_it_all() {
    let root = std::env::temp_dir().join(format!("tern-ui-caret-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let mut harness = open_in(&root);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::L);
    harness.step();
    harness.step();
    let field = harness
        .get_by_role_and_label(egui::Role::TextInput, "Address")
        .rect();
    let click = |harness: &mut Harness<'_, (bool, Files)>, x: f32| {
        let at = egui::pos2(x, field.center().y);
        std::thread::sleep(Duration::from_millis(400));
        harness.drag_at(at);
        harness.step();
        harness.drop_at(at);
        harness.step();
        harness.step();
        let id = egui::Id::unique("tern-address");
        let state = egui::TextEdit::load_state(&harness.ctx, id).unwrap();
        let range = state.cursor.char_range().unwrap();
        (
            range.secondary.index.min(range.primary.index),
            range.primary.index.max(range.secondary.index),
        )
    };
    let length = harness.state().1.path_text.chars().count();

    let (from, to) = click(&mut harness, field.left() + 40.0);
    assert_eq!(from, to, "a cursor, not a selection");
    assert!(to.0 > 0 && to.0 < length, "{to:?}");

    let (from, to) = click(&mut harness, field.right() - 4.0);
    assert_eq!((from.0, to.0), (0, length));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn show_in_folder_selects_what_was_asked_for() {
    use tern_win::reveal::{DESELECT_OTHERS, SELECT, Wanted};

    let root = std::env::temp_dir().join(format!("tern-reveal-ui-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(root.join(name), "x").unwrap();
    }
    let mut harness = open_in(&root);
    let ask = |harness: &mut Harness<'_, (bool, Files)>, name: &str, flags| {
        let path = root.join(name);
        let queue = harness.state().1.reveal.wanted.clone();
        queue.lock().unwrap().push(Wanted { path, flags });
    };
    let chosen = |files: &Files| {
        let chosen = files.selection.iter();
        chosen
            .map(|i| files.entries[i].name.clone())
            .collect::<Vec<_>>()
    };

    // As Windows sends two files: the first replaces the selection.
    ask(&mut harness, "b.txt", SELECT | DESELECT_OTHERS);
    ask(&mut harness, "c.txt", SELECT);
    settle(&mut harness);
    assert_eq!(chosen(&harness.state().1), ["b.txt", "c.txt"]);

    // A file that appeared after the folder was listed, like a new download.
    fs::write(root.join("new.txt"), "x").unwrap();
    ask(&mut harness, "new.txt", SELECT | DESELECT_OTHERS);
    wait_for(&mut harness, |files| chosen(files) == ["new.txt"]);

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_folder_grouped_by_date_has_headings_that_fold() {
    let root = std::env::temp_dir().join(format!("tern-group-test-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("fresh.txt"), "new").unwrap();
    let old = fs::File::create(root.join("ancient.txt")).unwrap();
    old.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(946_728_000))
        .unwrap();
    drop(old);

    let start = root.clone();
    let mut harness = Harness::builder()
        .with_size([1000.0, 600.0])
        .build_ui_state(
            |ui, (ready, files): &mut (bool, Files)| {
                if *ready {
                    files.show(ui);
                } else {
                    tern_ui::install(ui.ctx());
                    *ready = true;
                }
            },
            (
                false,
                Files::new(start, Settings::default(), None, &egui::Context::default()),
            ),
        );
    settle(&mut harness);
    assert!(harness.query_by_label("Today").is_none());

    harness.state_mut().1.toggle_group();
    harness.step();
    harness.step();
    harness.get_by_label("A long time ago");
    harness.get_by_label("fresh.txt");

    harness.get_by_label("Today").click();
    harness.step();
    harness.step();
    assert!(harness.query_by_label("fresh.txt").is_none());
    harness.get_by_label("ancient.txt");
    harness.get_by_label("Today");

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn pasted_addresses_lose_quotes_and_extra_lines() {
    use crate::address::clean_pasted;
    assert_eq!(clean_pasted("\"C:\\a b\\c.txt\"\r\n"), "C:\\a b\\c.txt");
    assert_eq!(clean_pasted("\n  D:\\x  \nsecond"), "D:\\x");
    assert_eq!(clean_pasted("   "), "");
}

#[test]
fn the_address_bar_pastes_what_is_typed_into_it() {
    let root = std::env::temp_dir().join(format!("tern-ui-paste-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let mut harness = open_in(&root);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::L);
    harness.step();
    harness.step();
    // A pasted line with quotes and a trailing newline lands as a tidy address.
    harness.state_mut().1.path_text.clear();
    harness.event(egui::Event::Paste("\"C:\\Windows\"\r\n".into()));
    harness.step();
    harness.step();
    assert_eq!(harness.state().1.path_text, "C:\\Windows");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_preview_pane_shows_inside_folders_zips_and_binary_files() {
    use std::io::Write;
    let root = std::env::temp_dir().join(format!("tern-ui-inside-{}", std::process::id()));
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/inner-note.txt"), "hi").unwrap();
    {
        let mut zip = zip::ZipWriter::new(fs::File::create(root.join("pack.zip")).unwrap());
        zip.start_file("packed-file.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"data").unwrap();
        zip.finish().unwrap();
    }
    fs::write(root.join("blob.dat"), [0u8, 1, 2, 0x41, 0x42]).unwrap();
    fs::write(root.join("data.json"), "{\"name\":\"tern\",\"list\":[1,2,3],\"padding\":\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"}").unwrap();
    let mut harness = open_in(&root);
    harness.state_mut().1.settings.preview = true;
    harness.step();

    harness.get_by_label("docs").click();
    for _ in 0..200 {
        harness.step();
        if harness.query_all_by_label("inner-note.txt").count() > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(harness.query_all_by_label("inner-note.txt").count() > 0);
    harness.get_by_label("pack.zip").click();
    for _ in 0..200 {
        harness.step();
        if harness.query_all_by_label("packed-file.txt").count() > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(harness.query_all_by_label("packed-file.txt").count() > 0);
    harness.get_by_label("blob.dat").click();
    settle(&mut harness);
    // The hex dump has the offset in front of the bytes.
    for _ in 0..600 {
        harness.step();
        if harness.query_all_by_label_contains("000000").count() > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(harness.query_all_by_label_contains("000000").count() > 0);
    harness.get_by_label("data.json").click();
    for _ in 0..600 {
        harness.step();
        if harness.query_all_by_label_contains("\"list\": [").count() > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(harness.query_all_by_label_contains("\"list\": [").count() > 0);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_delete_stopped_by_a_program_says_which() {
    let root = std::env::temp_dir().join(format!("tern-blocked-{}", std::process::id()));
    let folder = root.join("busy");
    fs::create_dir_all(&folder).unwrap();
    let mut child = std::process::Command::new("cmd")
        .args(["/c", "pause"])
        .current_dir(&folder)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut harness = open_in(&root);

    harness.get_by_label("busy").click();
    harness.step();
    harness.key_press(Key::Delete);
    wait_for(&mut harness, |app| app.dialog.is_some());
    child.kill().unwrap();
    child.wait().unwrap();

    assert!(folder.exists());
    assert!(matches!(
        &harness.state().1.dialog,
        Some(crate::dialogs::Dialog::Holders {
            after_delete: true,
            found: Some(Ok(found)),
            ..
        }) if found.holders.iter().any(|h| h.id == child.id())
    ));
    fs::remove_dir_all(&root).unwrap();
}
