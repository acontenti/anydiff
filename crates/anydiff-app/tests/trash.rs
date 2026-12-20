//! Moving files of a folder comparison to the Trash, with a Trash of its own.
//!
//! Its own process: it points the freedesktop Trash to a temporary folder, so that the tests do not
//! fill the Trash of the user. Windows and macOS have no such setting, so it runs on the others.
#![cfg(all(unix, not(target_os = "macos")))]

use std::time::{Duration, Instant};

use anydiff_app::App;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

fn wait_until_loaded(harness: &mut Harness<'_, App>) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        harness.step();
        if !harness.state().is_loading() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!harness.state().is_loading(), "the comparison did not load");
    harness.run();
}

#[test]
fn files_and_folders_go_to_the_trash() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.rs", "1\n")
        .write("b/one.rs", "ONE\n")
        .write("b/extra.txt", "x\n")
        .write("b/old/gone.rs", "g\n");
    let data = repo.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    // SAFETY: the only test of this process sets it before it starts any thread.
    unsafe { std::env::set_var("XDG_DATA_HOME", &data) };
    let dir = |name: &str| repo.path().join(name).display().to_string();

    let mut harness = Harness::builder()
        .with_size([900.0, 360.0])
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), App::start());
    harness.run();
    let start = harness.state_mut().start_screen().unwrap();
    start.left = dir("a");
    start.right = dir("b");
    harness.run();
    harness
        .get_by_label(&format!("{}  Compare", icon::ARROWS_LEFT_RIGHT))
        .click();
    wait_until_loaded(&mut harness);

    for row in ["extra.txt", "old/"] {
        let center = harness.get_by_label(row).rect().center();
        harness.hover_at(center);
        harness.run();
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        harness.run();
        harness
            .get_by_label(&format!("{}  Move to the Trash on the right", icon::TRASH))
            .click();
        harness.run();
        harness.get_by_label("Move to the Trash").click();
        wait_until_loaded(&mut harness);
    }
    assert!(!repo.path().join("b/extra.txt").exists());
    assert!(!repo.path().join("b/old").exists());
    let trashed = data.join("Trash/files");
    assert_eq!(
        std::fs::read_to_string(trashed.join("extra.txt")).unwrap(),
        "x\n"
    );
    assert!(trashed.join("old/gone.rs").exists());
    assert!(data.join("Trash/info/extra.txt.trashinfo").exists());
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["one.rs"]
    );
}
