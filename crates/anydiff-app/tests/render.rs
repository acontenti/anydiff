use std::time::{Duration, Instant};

use anydiff_app::{App, FileInput, Loaded, Side};
use anydiff_core::content::decode;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const LEFT: &str = r#"use std::io;

/// Reads a number from stdin.
fn read_number() -> io::Result<i64> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().parse().unwrap_or(0))
}

fn main() {
    let a = read_number().unwrap();
    let b = read_number().unwrap();
    println!("{}", a + b);
}

fn unused() {
    println!("old");
}
"#;

const RIGHT: &str = r#"use std::io;

/// Reads a number from stdin, or zero.
fn read_number() -> io::Result<i64> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().parse().unwrap_or_default())
}

fn main() {
    let a = read_number().unwrap();
    let b = read_number().unwrap();
    let c = read_number().unwrap();
    println!("{}", a + b + c);
}
"#;

/// No view collapses the unchanged lines.
const SHOW_ALL: anydiff_app::Collapse = anydiff_app::Collapse {
    side_by_side: false,
    unified: false,
};

fn input(label: &str, text: &str) -> FileInput {
    FileInput {
        label: label.to_string(),
        path: label.split('@').next().unwrap().into(),
        revision: label.split_once('@').map(|(_, rev)| rev.to_string()),
        content: Some(decode(text.as_bytes().to_vec())),
        disk_path: None,
        disk_bytes: None,
        ..FileInput::default()
    }
}

/// Runs frames until the syntax colors are ready, then renders.
/// With `ANYDIFF_RENDER_DIR` set, the image is saved there as `<name>.png`.
fn render(app: App, size: [f32; 2], name: &str, setup: impl Fn(&mut Harness<'_, App>)) {
    let mut harness = Harness::builder()
        .with_size(size)
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    for _ in 0..20 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    setup(&mut harness);
    harness.run();
    let image = harness.render().expect("render the window");
    if let Some(path) = render_path(name) {
        image.save(path).expect("save the image");
    }
}

#[test]
fn file_view_side_by_side() {
    let app = App::from_loaded(Loaded::Files(
        input("main.rs@HEAD~1", LEFT),
        input("main.rs", RIGHT),
    ));
    render(app, [1100.0, 420.0], "file_side_by_side", |_| {});
}

#[test]
fn file_view_unified() {
    let mut app = App::from_loaded(Loaded::Files(
        input("main.rs@HEAD~1", LEFT),
        input("main.rs", RIGHT),
    ));
    app.set_view_mode(anydiff_app::ViewMode::Unified);
    render(app, [900.0, 520.0], "file_unified", |_| {});
}

#[test]
fn the_first_f7_goes_to_a_change_on_the_first_line() {
    let app = App::from_loaded(Loaded::Files(
        input("a", "1\n2\n3\n4\n5\n"),
        input("b", "one\n2\n3\n4\nfive\n"),
    ));
    let mut harness = start_harness(app, [900.0, 300.0]);
    for line in [0, 4] {
        harness.key_press(egui::Key::F7);
        harness.run();
        assert_eq!(harness.state_mut().file_view().unwrap().cursor().0, line);
    }
}

#[test]
fn a_long_line_with_many_colors_draws_at_once() {
    let line = "var a=1,b=\"x\";".repeat(1500) + "\n";
    let app = App::from_loaded(Loaded::Files(
        input("a.js", &line),
        input("b.js", &line.replacen("b=", "c=", 1)),
    ));
    let mut harness = start_harness(app, [1000.0, 420.0]);
    // The colors come from a background thread.
    for _ in 0..40 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    let start = Instant::now();
    harness.run_steps(5);
    let time = start.elapsed();
    assert!(time < Duration::from_secs(4), "5 frames took {time:?}");
}

#[test]
fn file_view_next_change_with_f7() {
    let long_left: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let long_right = long_left.replace("line 150\n", "line 150 changed\n");
    let app = App::from_loaded(Loaded::Files(
        input("a.txt", &long_left),
        input("b.txt", &long_right),
    ));
    render(app, [900.0, 300.0], "file_after_f7", |harness| {
        harness.key_press(egui::Key::F7);
        harness.run();
    });
}

fn folder_app() -> (anydiff_testutil::TestRepo, App) {
    use anydiff_core::{CompareOptions, Locator, Source, compare::compare};
    let repo = anydiff_testutil::TestRepo::new();
    let body = |name: &str| {
        (0..12)
            .map(|i| format!("{name} line {i}\n"))
            .collect::<String>()
    };
    repo.write("src/main.rs", LEFT)
        .write("src/lexer.rs", &body("lexer"))
        .write("src/old_name.rs", &body("renamed"))
        .write("docs/guide.md", "# Guide\n")
        .write("docs/api.md", "# API\n")
        .write("build.rs", "fn main() {}\n")
        .write("removed.txt", "gone\n");
    repo.commit("first");
    repo.write("src/main.rs", RIGHT);
    repo.rename("src/old_name.rs", "src/parser/new_name.rs");
    repo.remove("removed.txt");
    repo.write("CHANGELOG.md", "## 0.2\n");
    repo.commit("second");

    let left = Source::open(&Locator::at_rev(repo.path(), "HEAD~1")).unwrap();
    let right = Source::open(&Locator::at_rev(repo.path(), "HEAD")).unwrap();
    let comparison = compare(&left, &right, &CompareOptions::default()).unwrap();
    let app = App::from_loaded(Loaded::Folders(Box::new(anydiff_app::FolderInput {
        left,
        right,
        comparison,
    })));
    (repo, app)
}

#[test]
fn folder_view_and_open_file() {
    let (_repo, mut app) = folder_app();
    assert_eq!(
        app.folder_view().unwrap().visible_paths(),
        [
            "src/",
            "src/parser/",
            "src/parser/new_name.rs",
            "src/main.rs",
            "CHANGELOG.md",
            "removed.txt"
        ]
    );
    let mut harness = Harness::builder()
        .with_size([800.0, 300.0])
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    harness.run();
    save(&mut harness, "folder");

    // Select src/main.rs with the arrow keys and open it with Enter.
    for _ in 0..4 {
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
    }
    harness.key_press(egui::Key::Enter);
    for _ in 0..10 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    harness.run();
    assert!(harness.state().shows_file());
    save(&mut harness, "folder_open_file");

    // Ctrl+W closes the tab of the file, and the folders show.
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::W);
    harness.run();
    assert!(!harness.state().shows_file());
    assert_eq!(harness.state().tabs().0.len(), 1);
}

#[test]
fn folder_view_with_equal_files() {
    let (_repo, mut app) = folder_app();
    let view = app.folder_view().unwrap();
    view.set_filters(anydiff_app::Filters {
        equal: true,
        ..view.filters
    });
    render(app, [800.0, 340.0], "folder_with_equal", |_| {});
}

/// With `ANYDIFF_RENDER_DIR` set, the path of the image `<name>.png` in that folder.
/// The folder is created if needed.
fn render_path(name: &str) -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("ANYDIFF_RENDER_DIR")?);
    std::fs::create_dir_all(&dir).expect("create the render folder");
    Some(dir.join(format!("{name}.png")))
}

fn save(harness: &mut Harness<'_, App>, name: &str) {
    let image = harness.render().expect("render the window");
    if let Some(path) = render_path(name) {
        image.save(path).expect("save the image");
    }
}

/// The key that goes to a line with Ctrl, or with Cmd on macOS.
const GO_TO_LINE: egui::Key = if cfg!(target_os = "macos") {
    egui::Key::L
} else {
    egui::Key::G
};

/// Each step of the harness is 0.25 s of input time, and egui takes a press longer than 0.8 s
/// as a long press. So the button is released after one step.
fn click(harness: &mut Harness<'_, App>, pos: egui::Pos2) {
    harness.hover_at(pos);
    harness.run();
    harness.drag_at(pos);
    harness.step();
    harness.drop_at(pos);
    harness.run();
}

/// A point of a line of the text on the screen, from its first line. The place of the text depends
/// on the rows of the toolbar, which are more with the wider font of some systems.
fn text_pos(harness: &mut Harness<'_, App>, x: f32, line: usize) -> egui::Pos2 {
    const LINE_HEIGHT: f32 = 15.0;
    let top = harness.state_mut().file_view().unwrap().text_top();
    egui::pos2(x, top + (line as f32 + 0.5) * LINE_HEIGHT)
}

fn click_text(harness: &mut Harness<'_, App>, x: f32, line: usize) {
    let pos = text_pos(harness, x, line);
    click(harness, pos);
}

#[test]
fn edit_save_undo_and_find() {
    use anydiff_app::Side;
    use anydiff_core::{Locator, Source};
    use egui::{Event, Key, Modifiers};

    let repo = anydiff_testutil::TestRepo::new();
    repo.write("main.rs", LEFT);
    repo.commit("first");
    repo.write("main.rs", RIGHT);
    let path = repo.path().join("main.rs");
    let left = Source::open(&Locator::at_rev(&path, "HEAD")).unwrap();
    let input = |source: &Source, disk: bool| FileInput {
        label: source.locator().to_string(),
        path: path.clone(),
        revision: (!disk).then(|| "HEAD".to_string()),
        content: Some(source.read_content().unwrap()),
        disk_path: disk.then(|| path.clone()),
        disk_bytes: disk.then(|| source.read().unwrap()),
        ..FileInput::default()
    };
    let right = Source::open(&Locator::disk(&path)).unwrap();
    let app = App::from_loaded(Loaded::Files(input(&left, false), input(&right, true)));
    let mut harness = Harness::builder()
        .with_size([1000.0, 420.0])
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    harness.run();

    // Click into the right pane, go to the end of the first line and type.
    click(&mut harness, egui::pos2(800.0, 200.0));
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Home);
    harness.key_press(Key::End);
    harness.event(Event::Text(" // edited".to_string()));
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert!(
        view.text(Side::Right)
            .starts_with("use std::io; // edited\n")
    );
    assert!(view.is_dirty());
    assert!(!view.is_writable(Side::Left));
    save(&mut harness, "edit_typed");

    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("use std::io; // edited\n")
    );
    assert!(!harness.state_mut().file_view().unwrap().is_dirty());

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.text(Side::Right), RIGHT);
    assert!(view.is_dirty());

    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    harness.run();
    harness.event(Event::Text("UNWRAP_OR".to_string()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(
        harness
            .state_mut()
            .file_view()
            .unwrap()
            .selected_text(Side::Right),
        "unwrap_or"
    );
    save(&mut harness, "edit_find");
}

#[test]
fn unsaved_edits_ask_before_closing_a_file_tab() {
    use anydiff_core::{CompareOptions, Locator, Source, compare::compare};
    use egui::{Event, Key};

    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "one\ntwo\n");
    repo.commit("first");
    repo.write("a.txt", "one\nTWO\n");
    let left = Source::open(&Locator::at_rev(repo.path(), "HEAD")).unwrap();
    let right = Source::open(&Locator::disk(repo.path())).unwrap();
    let comparison = compare(&left, &right, &CompareOptions::default()).unwrap();
    let app = App::from_loaded(Loaded::Folders(Box::new(anydiff_app::FolderInput {
        left,
        right,
        comparison,
    })));
    // The toolbar has one row, also with a wider font.
    let mut harness = start_harness(app, [1400.0, 400.0]);
    harness.state_mut().folder_view().unwrap().open_request = Some((0, false));
    harness.run();
    assert!(
        harness
            .state_mut()
            .file_view()
            .unwrap()
            .is_writable(anydiff_app::Side::Right)
    );

    click_text(&mut harness, 1100.0, 0);
    harness.event(Event::Text("x".to_string()));
    harness.run();
    assert!(harness.state().has_unsaved_edits());

    harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::W);
    harness.run();
    assert!(harness.state().shows_file());
    save(&mut harness, "unsaved_dialog");

    harness.get_by_label("Discard").click();
    harness.run();
    assert!(!harness.state().shows_file());
    assert_eq!(
        std::fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "one\nTWO\n"
    );
}

/// Asks the window to close, as its close button does, and draws the frames after it.
fn close_window(harness: &mut Harness<'_, App>) {
    let root = |harness: &mut Harness<'_, App>| {
        let viewports = &mut harness.input_mut().viewports;
        std::mem::take(&mut viewports.entry(egui::ViewportId::ROOT).or_default().events)
    };
    root(harness);
    let viewports = &mut harness.input_mut().viewports;
    let events = &mut viewports.get_mut(&egui::ViewportId::ROOT).unwrap().events;
    events.push(egui::ViewportEvent::Close);
    harness.step();
    root(harness);
    harness.run();
}

#[test]
fn closing_the_last_empty_tab_closes_the_window() {
    use egui::ViewportCommand::Close;
    let ctx = egui::Context::default();
    let mut app = App::start();
    let close_tab = |app: &mut App| {
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.show(ui));
        output.textures_delta.clear();
        let root = &output.viewport_output[&egui::ViewportId::ROOT];
        root.commands.contains(&Close)
    };
    // A field with a path is no reason to close the window.
    app.start_screen().unwrap().left = "a.txt".to_string();
    assert!(!close_tab(&mut app));
    assert!(app.start_screen().unwrap().left.is_empty());
    assert!(close_tab(&mut app));
}

/// Opens a comparison of two files on disk in a new tab, and types in its right side.
fn open_and_edit(
    harness: &mut Harness<'_, App>,
    left: std::path::PathBuf,
    right: std::path::PathBuf,
) {
    let open = anydiff_app::Open {
        sides: vec![
            anydiff_core::Locator::disk(left),
            anydiff_core::Locator::disk(right),
        ],
        ..Default::default()
    };
    let ctx = harness.ctx.clone();
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(harness);
    click_text(harness, 700.0, 0);
    type_text(harness, "x");
    assert!(harness.state().has_unsaved_edits());
}

#[test]
fn closing_the_window_asks_about_every_tab_with_edits() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    for name in ["a1", "b1", "a2", "b2"] {
        repo.write(name, "one\ntwo\n");
    }
    let file = |name: &str| repo.path().join(name);
    let mut harness = start_harness(App::start(), [1000.0, 400.0]);
    open_and_edit(&mut harness, file("a1"), file("b1"));
    open_and_edit(&mut harness, file("a2"), file("b2"));

    // The first tab is saved, and the question about the second one is cancelled.
    close_window(&mut harness);
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(repo.read("b1"), "onex\ntwo\n");
    close_window(&mut harness);
    harness.get_by_label("Cancel").click();
    harness.run();

    // New edits in the first tab are asked about again.
    press(&mut harness, Modifiers::COMMAND, Key::S);
    press(&mut harness, Modifiers::COMMAND, Key::Tab);
    click_text(&mut harness, 700.0, 0);
    type_text(&mut harness, "y");
    close_window(&mut harness);
    harness.get_by_label("Discard");
}

#[test]
fn a_file_that_changed_while_its_tab_was_hidden_is_not_overwritten() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    for name in ["a1", "b1", "a2", "b2"] {
        repo.write(name, "one\n");
    }
    let file = |name: &str| anydiff_core::Locator::disk(repo.path().join(name));
    let mut harness = start_harness(App::start(), [1000.0, 400.0]);
    let ctx = harness.ctx.clone();
    // Both comparisons load at once, and only the second one is on the screen.
    for (left, right) in [("a1", "b1"), ("a2", "b2")] {
        let open = anydiff_app::Open {
            sides: vec![file(left), file(right)],
            ..Default::default()
        };
        harness.state_mut().open_tab(open, &ctx);
    }
    wait_until_loaded(&mut harness);
    std::thread::sleep(Duration::from_millis(500));
    repo.write("b1", "changed by another program\n");
    press(&mut harness, Modifiers::COMMAND, Key::Tab);
    wait_until_loaded(&mut harness);
    assert!(shown_file(&mut harness).ends_with("b1"));

    click_text(&mut harness, 700.0, 0);
    type_text(&mut harness, "x");
    press(&mut harness, Modifiers::COMMAND, Key::S);
    // The text of the disk was loaded before the edit, or the save asks about it.
    let text = repo.read("b1").replace('x', "");
    assert!(text.starts_with("changed by another program"), "{text}");
}

#[test]
fn saving_asks_about_characters_and_bytes_that_would_change() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    let path = |name: &str| repo.path().join(name);
    let latin = b"perch\xe9 citt\xe0 caff\xe8 pi\xf9\n";
    std::fs::write(path("a"), latin).unwrap();
    std::fs::write(path("b"), latin).unwrap();
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(
        &mut harness,
        &path("a").display().to_string(),
        &path("b").display().to_string(),
    );
    click_text(&mut harness, 960.0, 0);
    type_text(&mut harness, " \u{2192}");
    // The file also changes on disk: both questions are asked, one after the other.
    std::fs::write(path("b"), "other\n").unwrap();
    press(&mut harness, Modifiers::COMMAND, Key::S);
    harness.get_by_label("Overwrite the disk version").click();
    harness.run();
    assert_eq!(repo.read("b"), "other\n");
    save(&mut harness, "encoding_dialog");
    harness.get_by_label("Save as UTF-8").click();
    harness.run();
    assert_eq!(
        repo.read("b"),
        "perch\u{e9} citt\u{e0} caff\u{e8} pi\u{f9} \u{2192}\n"
    );
    assert!(!harness.state().has_unsaved_edits());

    // A merge of a file with bytes that do not decode asks before it changes them.
    // They are below the lines on the screen: the test fonts cannot draw them.
    let mut bytes = b"\xef\xbb\xbf".to_vec();
    bytes.extend("line\n".repeat(60).bytes());
    bytes.extend(b"caff\xe8\n");
    for name in ["left", "base", "right"] {
        std::fs::write(path(name), &bytes).unwrap();
    }
    let open = anydiff_app::Open {
        sides: ["left", "base", "right"]
            .iter()
            .map(|name| anydiff_core::Locator::disk(path(name)))
            .collect(),
        output: Some(path("base")),
        ..Default::default()
    };
    let ctx = harness.ctx.clone();
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(&mut harness);
    press(&mut harness, Modifiers::COMMAND, Key::S);
    harness.get_by_label("Save anyway");
    assert_eq!(std::fs::read(path("base")).unwrap(), bytes);
}

#[test]
fn a_minimized_window_shows_again_to_ask_about_edits() {
    use egui::ViewportCommand;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "one\n").write("b", "one\n");
    let mut harness = start_harness(App::start(), [1000.0, 400.0]);
    open_and_edit(&mut harness, repo.path().join("a"), repo.path().join("b"));

    // eframe runs only the logic of a minimized window, without a frame.
    let mut input = egui::RawInput::default();
    let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    root.events.push(egui::ViewportEvent::Close);
    let ctx = harness.ctx.clone();
    let output = ctx.run_logic(&input, |ctx| {
        let mut frame = eframe::Frame::_new_kittest();
        eframe::App::logic(harness.state_mut(), ctx, &mut frame);
    });
    let commands = &output.viewport_commands[&egui::ViewportId::ROOT];
    assert!(commands.contains(&ViewportCommand::CancelClose));
    assert!(commands.contains(&ViewportCommand::Minimized(false)));
    // The next frame asks.
    harness.run();
    harness.get_by_label("Discard");
}

#[test]
fn light_theme() {
    let app = App::from_loaded(Loaded::Files(
        input("main.rs@HEAD~1", LEFT),
        input("main.rs", RIGHT),
    ));
    render(app, [1100.0, 460.0], "light_file", |harness| {
        harness.ctx.set_theme(egui::ThemePreference::Light);
        for _ in 0..20 {
            harness.step();
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let (_repo, app) = folder_app();
    render(app, [800.0, 300.0], "light_folder", |harness| {
        harness.ctx.set_theme(egui::ThemePreference::Light);
        harness.run();
    });
}

#[test]
fn both_sides_editable() {
    use anydiff_app::Side;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("old/main.rs", LEFT).write("new/main.rs", RIGHT);
    let disk = |rel: &str| {
        let path = repo.path().join(rel);
        FileInput {
            label: rel.to_string(),
            path: rel.into(),
            revision: None,
            content: Some(decode(std::fs::read(&path).unwrap())),
            disk_bytes: Some(std::fs::read(&path).unwrap()),
            disk_path: Some(path),
            ..FileInput::default()
        }
    };
    let mut app = App::from_loaded(Loaded::Files(disk("old/main.rs"), disk("new/main.rs")));
    let view = app.file_view().unwrap();
    assert!(view.is_writable(Side::Left));
    assert!(view.is_writable(Side::Right));
    render(app, [1100.0, 460.0], "both_editable", |_| {});

    let app = App::from_loaded(Loaded::Files(disk("old/main.rs"), disk("new/main.rs")));
    render(app, [1100.0, 460.0], "both_editable_light", |harness| {
        harness.ctx.set_theme(egui::ThemePreference::Light);
        for _ in 0..20 {
            harness.step();
            std::thread::sleep(Duration::from_millis(20));
        }
        // The first block of the left side, to show a button under the pointer.
        harness.hover_at(egui::pos2(536.0, 155.0));
        harness.run();
    });
}

#[test]
fn current_change_is_outlined() {
    let app = App::from_loaded(Loaded::Files(
        input("main.rs@HEAD~1", LEFT),
        input("main.rs", RIGHT),
    ));
    let mut harness = Harness::builder()
        .with_size([1100.0, 460.0])
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    harness.run();
    assert_eq!(
        harness.state_mut().file_view().unwrap().current_change(),
        None
    );
    harness.key_press(egui::Key::F7);
    harness.run();
    harness.key_press(egui::Key::F7);
    harness.run();
    assert_eq!(
        harness.state_mut().file_view().unwrap().current_change(),
        Some(1)
    );
    for _ in 0..10 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    harness.run();
    save(&mut harness, "current_change");

    harness.key_press(egui::Key::F7);
    harness.run();
    assert_eq!(
        harness.state_mut().file_view().unwrap().current_change(),
        Some(2)
    );
    save(&mut harness, "current_change_curve");
}

/// Many small changes next to a long removed block, so the two sides are far apart and the bands are steep.
#[test]
fn steep_bands() {
    let left: String = (0..120)
        .map(|i| match i {
            3 | 6 | 9 | 12 | 50 | 53 | 56 | 60 | 61 | 66 => format!("old line {i}\n"),
            _ => format!("line {i}\n"),
        })
        .collect();
    let right: String = (0..120)
        .filter(|i| !(16..44).contains(i))
        .map(|i| match i {
            3 | 6 | 9 | 12 | 50 | 53 | 56 | 60 | 61 | 66 => format!("new line {i}\n"),
            _ => format!("line {i}\n"),
        })
        .collect();
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("old.txt", &left).write("new.txt", &right);
    let disk = |rel: &str| {
        let path = repo.path().join(rel);
        FileInput {
            label: rel.to_string(),
            path: rel.into(),
            revision: None,
            content: Some(decode(std::fs::read(&path).unwrap())),
            disk_bytes: Some(std::fs::read(&path).unwrap()),
            disk_path: Some(path),
            ..FileInput::default()
        }
    };
    let app = App::from_loaded(Loaded::Files(disk("old.txt"), disk("new.txt")));
    let mut harness = Harness::builder()
        .with_size([900.0, 560.0])
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    harness.run();
    for _ in 0..4 {
        harness.key_press(egui::Key::F7);
        harness.run();
    }
    harness.key_press(egui::Key::F7);
    harness.run();
    for _ in 0..10 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    harness.run();
    save(&mut harness, "steep_bands");
}

#[test]
fn equal_folder_expands_to_its_files() {
    let (_repo, mut app) = folder_app();
    let view = app.folder_view().unwrap();
    view.set_filters(anydiff_app::Filters {
        equal: true,
        ..view.filters
    });
    assert_eq!(view.visible_paths()[0], "docs/");
    let mut harness = Harness::builder()
        .with_size([800.0, 360.0])
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    harness.run();
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    let paths = harness.state_mut().folder_view().unwrap().visible_paths();
    assert_eq!(&paths[..3], ["docs/", "docs/api.md", "docs/guide.md"]);
    save(&mut harness, "folder_equal_expanded");
}

#[test]
fn merge_window() {
    use anydiff_app::{MergeInput, Side};
    let base = "use std::io;\n\nfn read() -> i64 {\n    0\n}\n\nfn main() {\n    let a = read();\n    println!(\"{}\", a);\n}\n";
    let left = "use std::io;\n\n/// Reads a number.\nfn read() -> i64 {\n    0\n}\n\nfn main() {\n    let a = read();\n    println!(\"{}\", a + 1);\n}\n";
    let right = "use std::io;\n\nfn read() -> i64 {\n    1\n}\n\nfn main() {\n    let a = read();\n    println!(\"a = {}\", a);\n}\n";
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("main.rs", base);
    let output = repo.path().join("main.rs");
    let merge =
        anydiff_core::merge::merge(left, base, right, &anydiff_core::DiffOptions::default());
    assert_eq!(merge.conflicts(), 1);
    let mut result = input("main.rs", base);
    result.disk_bytes = Some(base.as_bytes().to_vec());
    result.disk_path = Some(output.clone());
    let app = App::from_loaded(Loaded::Merge(Box::new(MergeInput {
        left: input("main.rs@ours", left),
        right: input("main.rs@theirs", right),
        result,
        merge,
    })));
    let mut harness = Harness::builder()
        .with_size([1300.0, 420.0])
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    for _ in 0..20 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    harness.key_press(egui::Key::F7);
    harness.run();
    harness.key_press(egui::Key::F7);
    harness.run();
    harness.key_press(egui::Key::F7);
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert!(view.is_merge());
    assert_eq!(view.current_change(), Some(2));
    save(&mut harness, "merge");

    // Apply the changes that are not conflicts, take the right side of the conflict and leave
    // out its left side, save, and the merge is done.
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.result_text(), base);
    assert_eq!(view.apply_non_conflicting(), 2);
    assert!(!view.result_text().contains("a + 1"));
    // The syntax colors of the result follow its new lines.
    for _ in 0..10 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    harness.run();
    save(&mut harness, "merge_applied");
    let view = harness.state_mut().file_view().unwrap();
    // The conflict is still the current change.
    assert_eq!(view.current_change(), Some(2));
    view.take(2, Side::Right, false);
    assert_eq!(view.unresolved(), 1);
    view.reject(2, Side::Left);
    assert_eq!(view.unresolved(), 0);
    assert_eq!(view.conflicts(), 0);
    assert!(view.save_all());
    assert!(view.merge_succeeded());
    harness.run();
    save(&mut harness, "merge_resolved");
    assert!(
        std::fs::read_to_string(&output)
            .unwrap()
            .contains("println!(\"a = {}\", a);")
    );
}

/// Runs frames until the history panel has loaded its commits.
fn wait_for_history(harness: &mut Harness<'_, App>) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        harness.step();
        if !harness.state_mut().history().unwrap().is_loading() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !harness.state_mut().history().unwrap().is_loading(),
        "the history did not load"
    );
    // The details of the commit load after the list, and draw frames until then.
    while harness.try_run().is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the details did not load"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs frames until the comparison that is loading is shown.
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

fn start_harness(app: App, size: [f32; 2]) -> Harness<'static, App> {
    let mut harness = Harness::builder()
        .with_size(size)
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    harness.run();
    harness
}

/// The labels of the file view, as `left  vs  right`.
fn labels(harness: &mut Harness<'_, App>) -> String {
    harness
        .state_mut()
        .file_view()
        .expect("a file view")
        .labels()
}

#[test]
fn start_screen_opens_swaps_and_changes_sides() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("old.txt", "one\ntwo\n")
        .write("new.txt", "one\nTWO\n")
        .write("other.txt", "three\n");
    let (old, new, other) = (
        repo.path().join("old.txt"),
        repo.path().join("new.txt"),
        repo.path().join("other.txt"),
    );
    let mut recents = anydiff_app::Recents::default();
    recents.add(
        &[
            anydiff_core::Locator::disk(repo.path().join("src")),
            anydiff_core::Locator::at_rev(repo.path().join("src"), "HEAD~1"),
        ],
        None,
    );
    let mut harness = start_harness(App::start().with_recents(recents), [1000.0, 520.0]);
    let start = harness
        .state_mut()
        .start_screen()
        .expect("the start screen");
    start.left = old.display().to_string();
    start.right = new.display().to_string();
    harness.run();
    save(&mut harness, "start");

    harness
        .get_by_label(&format!("{}  Compare", icon::ARROWS_LEFT_RIGHT))
        .click();
    wait_until_loaded(&mut harness);
    let (old, new, other) = (
        old.display().to_string(),
        new.display().to_string(),
        other.display().to_string(),
    );
    assert_eq!(labels(&mut harness), format!("{old}  vs  {new}"));
    assert_eq!(harness.state().recents().len(), 2);
    assert_eq!(harness.state().recents()[0], [old.clone(), new.clone()]);

    harness.get_by_label(icon::ARROWS_LEFT_RIGHT).click();
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), format!("{new}  vs  {old}"));

    // Replace the right side through the dialog of its header.
    harness
        .get_all_by_label(icon::FOLDER_OPEN)
        .nth(1)
        .unwrap()
        .click();
    harness.run();
    let field = harness.get_by_role(egui::accesskit::Role::TextInput);
    field.click();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text(&other);
    harness.run();
    save(&mut harness, "change_side");
    harness.get_by_label("Replace").click();
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), format!("{new}  vs  {other}"));
    assert!(harness.state().message().is_none());

    // A file that does not exist leaves the comparison as it is, with the error.
    harness
        .get_all_by_label(icon::FOLDER_OPEN)
        .next()
        .unwrap()
        .click();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .click();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text(&format!("{old}.missing"));
    harness.run();
    harness.get_by_label("Replace").click();
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), format!("{new}  vs  {other}"));
    assert!(harness.state().message().is_some());

    // The plus button goes back to the start screen with the sides of the comparison.
    harness.get_by_label(icon::PLUS).click();
    harness.run();
    let start = harness
        .state_mut()
        .start_screen()
        .expect("the start screen");
    assert_eq!(start.sides(), [new, other]);
}

#[test]
fn single_sides_meet_on_the_start_screen() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "1\n")
        .write("b.txt", "2\n")
        .write("c.txt", "3\n")
        .write("Z.txt", "4\n");
    let path = |name: &str| repo.path().join(name).display().to_string();
    let send = |harness: &mut Harness<'_, App>, name: &str, second: u64| {
        let started = std::time::UNIX_EPOCH + std::time::Duration::from_secs(second);
        let open = anydiff_app::Open {
            sides: vec![anydiff_core::Locator::disk(repo.path().join(name))],
            started: Some(started),
            ..Default::default()
        };
        let ctx = harness.ctx.clone();
        harness.state_mut().open_tab(open, &ctx);
        harness.step();
    };
    let mut harness = start_harness(App::start(), [1000.0, 520.0]);
    send(&mut harness, "b.txt", 10);
    // The same file again is not a comparison.
    send(&mut harness, "b.txt", 20);
    let sides = harness.state_mut().start_screen().unwrap().sides();
    assert_eq!(sides, [path("b.txt"), String::new()]);
    send(&mut harness, "a.txt", 30);
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", path("b.txt"), path("a.txt"))
    );
    assert_eq!(harness.state().tabs().0.len(), 1);

    // A comparison on the screen stays, and the next side goes to a new tab.
    send(&mut harness, "c.txt", 40);
    assert_eq!(harness.state().tabs().0.len(), 2);
    let sides = harness.state_mut().start_screen().unwrap().sides();
    assert_eq!(sides, [path("c.txt"), String::new()]);
    harness.run();
    save(&mut harness, "one_side");
    // Sides of commands that started together are compared, in the order of their paths, and
    // the older side waits again.
    send(&mut harness, "Z.txt", 50);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().recents()[0], [path("c.txt"), path("Z.txt")]);
    send(&mut harness, "a.txt", 50);
    wait_until_loaded(&mut harness);
    // The comparison that the user did not ask for is not in the recent list.
    assert_eq!(
        harness.state().recents(),
        [
            [path("a.txt"), path("Z.txt")],
            [path("b.txt"), path("a.txt")]
        ]
    );
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", path("a.txt"), path("Z.txt"))
    );
    assert_eq!(harness.state().tabs().0.len(), 3);
    harness.key_press_modifiers(
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::Tab,
    );
    harness.run();
    let sides = harness.state_mut().start_screen().unwrap().sides();
    assert_eq!(sides, [path("c.txt"), String::new()]);
    // The same file chosen twice is compared once.
    send(&mut harness, "b.txt", 60);
    send(&mut harness, "b.txt", 61);
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", path("c.txt"), path("b.txt"))
    );
    assert_eq!(harness.state().tabs().0.len(), 3);
}

#[test]
fn only_the_lists_of_the_start_screen_scroll() {
    let recents = anydiff_app::Recents::default();
    let mut harness = start_harness(App::start().with_recents(recents), [1000.0, 560.0]);
    let repo = anydiff_testutil::TestRepo::new();
    for i in 0..12 {
        let name = format!("{i:02}.txt");
        repo.write(&name, "text\n");
        let open = anydiff_app::Open {
            sides: vec![
                anydiff_core::Locator::disk(repo.path().join(&name)),
                anydiff_core::Locator::disk(repo.path().join("00.txt")),
            ],
            ..Default::default()
        };
        let ctx = harness.ctx.clone();
        harness.state_mut().open_tab(open, &ctx);
        wait_until_loaded(&mut harness);
    }
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::T);
    save(&mut harness, "start_lists");
    let compare = format!("{}  Compare", egui_phosphor::regular::ARROWS_LEFT_RIGHT);
    let version = format!("anydiff {}", env!("CARGO_PKG_VERSION"));
    let place = |harness: &Harness<'_, App>, label: &str| harness.get_by_label(label).rect();
    let (button, about) = (place(&harness, &compare), place(&harness, &version));
    let recent = place(&harness, "Recent");
    assert!(about.bottom() < 560.0, "{about:?}");
    harness.hover_at(egui::pos2(400.0, recent.bottom() + 30.0));
    harness.run();
    for _ in 0..5 {
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
    }
    save(&mut harness, "start_lists_scrolled");
    assert_eq!(place(&harness, &compare), button);
    assert_eq!(place(&harness, &version), about);
    assert!(
        harness
            .query_by_label("Recent")
            .is_none_or(|label| label.rect().top() < recent.top())
    );
}

#[test]
fn the_start_screen_shows_uncommitted_changes() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "1\n");
    repo.commit("first");
    repo.write("a.txt", "2\n").write("new.txt", "new\n");
    let root = real(repo.path()).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 620.0]);
    // A left side alone, for a file that the commit does not have
    let new = format!("{root}{}new.txt", std::path::MAIN_SEPARATOR);
    harness.state_mut().start_screen().unwrap().left = new.clone();
    harness.run();
    let compare = format!("{}  Compare", icon::ARROWS_LEFT_RIGHT);
    harness.get_by_label(&compare).click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), format!("{new}@HEAD  vs  {new}"));

    // Its repository is on the next start screen, with its changes one click away.
    harness.get_by_label(icon::PLUS).click();
    harness.run();
    save(&mut harness, "uncommitted");
    harness
        .get_by_label(&format!("{}  {root}", icon::GIT_BRANCH))
        .click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["a.txt", "new.txt"]
    );

    // A path outside Git says what is missing.
    let outside = repo.path().parent().unwrap().join("outside.txt");
    std::fs::write(&outside, "").unwrap();
    let mut harness = start_harness(App::start(), [1000.0, 620.0]);
    harness.state_mut().start_screen().unwrap().left = outside.display().to_string();
    harness.run();
    harness.get_by_label(&compare).click();
    harness.run();
    let error = harness.state_mut().start_screen().unwrap().error.clone();
    assert!(error.unwrap().starts_with("Enter a right side"));
}

#[test]
fn a_missing_side_stays_empty_and_a_missing_revision_is_an_error() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "1\n");
    repo.commit("first");
    repo.branch("feature");
    repo.write("new.txt", "new\n");
    repo.commit("on the branch");
    let root = real(repo.path()).display().to_string();
    let new = format!("{root}{}new.txt", std::path::MAIN_SEPARATOR);
    let open = |harness: &mut Harness<'_, App>, left: &str| {
        harness.state_mut().start_screen().unwrap().left = left.to_string();
        harness.state_mut().start_screen().unwrap().right.clear();
        harness.run();
        let compare = format!("{}  Compare", egui_phosphor::regular::ARROWS_LEFT_RIGHT);
        harness.get_by_label(&compare).click();
        harness.step();
        wait_until_loaded(harness);
    };
    // The recent list opens a file again that only one of the two branches has.
    let mut harness = start_harness(App::start(), [1400.0, 620.0]);
    open(&mut harness, &format!("{new}@main..feature"));
    let title = format!("{new}@main  vs  {new}@feature");
    assert_eq!(labels(&mut harness), title);
    harness.get_by_label(egui_phosphor::regular::PLUS).click();
    harness.run();
    harness.get_by_label(&title).click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), title);

    // A file that was deleted from disk, with a name that looks like a revision
    let mut harness = start_harness(App::start(), [1400.0, 620.0]);
    let odd = format!("{root}{}icon@2x.txt", std::path::MAIN_SEPARATOR);
    repo.write("icon@2x.txt", "icon\n");
    repo.commit("icon");
    std::fs::remove_file(&odd).unwrap();
    open(&mut harness, &odd);
    let title = format!("{odd}@HEAD  vs  {odd}");
    assert_eq!(labels(&mut harness), title);
    let session = harness.state().session_text();
    harness.get_by_label(egui_phosphor::regular::PLUS).click();
    harness.run();
    harness.get_by_label(&title).click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), title);
    // A new tab has the two sides in its fields.
    harness.get_by_label(egui_phosphor::regular::PLUS).click();
    harness.run();
    let compare = format!("{}  Compare", egui_phosphor::regular::ARROWS_LEFT_RIGHT);
    harness.get_by_label(&compare).click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), title);
    let app = App::start().with_session(&session, &egui::Context::default());
    let mut harness = start_harness(app, [1400.0, 620.0]);
    wait_until_loaded(&mut harness);
    assert_eq!(labels(&mut harness), title);

    // A file of the recent list that is gone is an error.
    let gone = repo.path().join("gone.txt");
    repo.write("gone.txt", "1\n");
    let mut recents = anydiff_app::Recents::default();
    let sides = [repo.path().join("a.txt"), gone.clone()].map(anydiff_core::Locator::disk);
    recents.add(&sides, None);
    std::fs::remove_file(&gone).unwrap();
    let mut harness = start_harness(App::start().with_recents(recents), [1400.0, 620.0]);
    let title = format!("{}  vs  {}", sides[0], sides[1]);
    harness.get_by_label(&title).click();
    harness.step();
    wait_until_loaded(&mut harness);
    let error = harness.state_mut().start_screen().unwrap().error.clone();
    assert!(error.unwrap().contains("gone.txt does not exist"));

    // The branch is deleted while its comparison is open.
    let mut harness = start_harness(App::start(), [1400.0, 620.0]);
    open(&mut harness, &format!("{root}@feature"));
    repo.checkout("main");
    repo.git(&["branch", "-D", "feature"]);
    harness.key_press(egui::Key::F5);
    harness.step();
    wait_until_loaded(&mut harness);
    let message = harness.state().message().unwrap().to_string();
    assert!(message.contains("\"feature\""), "{message}");
}

#[derive(Debug)]
struct Dropped(std::path::PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn drop_files(harness: &mut Harness<'_, App>, paths: &[std::path::PathBuf]) {
    harness.input_mut().dropped_files = paths
        .iter()
        .map(|p| std::sync::Arc::new(Dropped(p.clone())) as _)
        .collect();
    harness.step();
    harness.input_mut().dropped_files.clear();
    // A drop can start loading a comparison, whose spinner keeps repainting: no `run` here.
    harness.step();
}

#[test]
fn dropped_files_fill_the_start_screen_and_replace_a_side() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "a\n")
        .write("b.txt", "b\n")
        .write("c.txt", "c\n");
    let path = |name: &str| repo.path().join(name);
    let mut harness = start_harness(App::start(), [900.0, 400.0]);
    drop_files(&mut harness, &[path("a.txt")]);
    drop_files(&mut harness, &[path("b.txt")]);
    let start = harness.state_mut().start_screen().unwrap();
    let text = |name: &str| path(name).display().to_string();
    assert_eq!(start.sides(), [text("a.txt"), text("b.txt")]);

    // Two files dropped on a comparison open a new one.
    harness.state_mut().start_screen().unwrap().left = text("c.txt");
    harness.get_by_label("Three-way merge").click();
    harness.run();
    harness.get_by_label("Three-way merge").click();
    harness.run();
    drop_files(&mut harness, &[path("a.txt"), path("b.txt")]);
    harness
        .get_by_label(&format!(
            "{}  Compare",
            egui_phosphor::regular::ARROWS_LEFT_RIGHT
        ))
        .click();
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", text("a.txt"), text("b.txt"))
    );

    // One file asks which side it replaces.
    drop_files(&mut harness, &[path("c.txt")]);
    harness.get_by_label("Replace left side").click();
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", text("c.txt"), text("b.txt"))
    );
    drop_files(&mut harness, &[path("a.txt"), path("c.txt")]);
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", text("a.txt"), text("c.txt"))
    );
}

#[test]
fn start_screen_shows_errors_and_merges() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("base.txt", "one\ntwo\nthree\n")
        .write("left.txt", "ONE\ntwo\nthree\n")
        .write("right.txt", "one\ntwo\nTHREE\n");
    let text = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [900.0, 400.0]);
    let start = harness.state_mut().start_screen().unwrap();
    start.left = text("left.txt");
    start.right = text("missing.txt");
    harness.run();
    let compare = format!("{}  Compare", egui_phosphor::regular::ARROWS_LEFT_RIGHT);
    harness.get_by_label(&compare).click();
    wait_until_loaded(&mut harness);
    let start = harness
        .state_mut()
        .start_screen()
        .expect("still the start screen");
    assert!(start.error.is_some());
    // A folder and a file cannot be compared.
    start.right = repo.path().display().to_string();
    harness.run();
    harness.get_by_label(&compare).click();
    wait_until_loaded(&mut harness);
    let start = harness.state_mut().start_screen().unwrap();
    assert!(
        start
            .error
            .as_deref()
            .unwrap()
            .contains("a folder and a file")
    );

    start.merge = true;
    start.base = text("base.txt");
    start.right = text("right.txt");
    harness.run();
    save(&mut harness, "start_merge");
    harness
        .get_by_label(&format!(
            "{}  Merge",
            egui_phosphor::regular::ARROWS_LEFT_RIGHT
        ))
        .click();
    wait_until_loaded(&mut harness);
    let view = harness.state_mut().file_view().expect("the merge");
    assert!(view.is_merge());
    // The result starts as the base, and the changes wait to be applied.
    assert_eq!(view.conflicts(), 0);
    assert_eq!(view.unresolved(), 2);
    assert_eq!(view.result_text(), "one\ntwo\nthree\n");
    harness
        .get_by_label(&format!(
            "{}  Apply non-conflicting",
            egui_phosphor::regular::LIGHTNING
        ))
        .click();
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.unresolved(), 0);
    assert_eq!(view.result_text(), "ONE\ntwo\nTHREE\n");
}

#[test]
fn the_palette_is_still_at_every_size_of_the_text() {
    use egui::{Key, Modifiers};
    let app = App::from_loaded(Loaded::Files(
        input("main.rs@HEAD~1", LEFT),
        input("main.rs", RIGHT),
    ));
    let mut harness = start_harness(app, [1100.0, 620.0]);
    for _ in 0..8 {
        press(&mut harness, Modifiers::COMMAND, Key::Plus);
        // `press` fails if the window goes on drawing frames.
        press(&mut harness, Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
        for _ in 0..12 {
            press(&mut harness, Modifiers::NONE, Key::ArrowDown);
        }
        press(&mut harness, Modifiers::NONE, Key::Escape);
    }
}

#[test]
fn zoom_keys_change_the_size_of_the_text() {
    let app = App::from_loaded(Loaded::Files(
        input("main.rs@HEAD~1", LEFT),
        input("main.rs", RIGHT),
    ));
    let mut harness = start_harness(app, [1100.0, 420.0]);
    for _ in 0..3 {
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Plus);
        harness.run();
    }
    assert!((harness.state().zoom() - 1.3).abs() < 1e-6);
    save(&mut harness, "zoom");
    assert!((harness.state().settings().zoom - 1.3).abs() < 1e-6);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num0);
    harness.run();
    assert_eq!(harness.state().zoom(), 1.0);
}

#[test]
fn a_tab_has_the_text_size_of_the_one_before() {
    use egui::{Key, Modifiers};
    let mut harness = start_harness(App::start(), [1100.0, 420.0]);
    press(&mut harness, Modifiers::COMMAND, Key::T);
    for _ in 0..3 {
        press(&mut harness, Modifiers::COMMAND, Key::Plus);
    }
    let zoom = harness.state().zoom();
    press(&mut harness, Modifiers::COMMAND, Key::Tab);
    assert_eq!(harness.state().zoom(), zoom);
    assert_eq!(harness.state().settings().zoom, zoom);
    press(&mut harness, Modifiers::COMMAND, Key::Num0);
    press(&mut harness, Modifiers::COMMAND, Key::Tab);
    assert_eq!(harness.state().zoom(), 1.0);
}

#[test]
fn options_of_the_command_line_are_not_saved() {
    use anydiff_core::{DiffOptions, Whitespace};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "one\n").write("b", "one \n");
    let file = |name: &str| anydiff_core::Locator::disk(repo.path().join(name));
    let given = DiffOptions {
        whitespace: Whitespace::Ignore,
        ..DiffOptions::default()
    };
    let mut harness = start_harness(App::start(), [1100.0, 420.0]);
    let open = anydiff_app::Open {
        sides: vec![file("a"), file("b")],
        options: Some(given),
        ..Default::default()
    };
    let ctx = harness.ctx.clone();
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state_mut().file_view().unwrap().options(), given);
    assert_eq!(harness.state().settings().options, DiffOptions::default());
    // Another choice in the toolbar is saved, without the option of the command line.
    harness.get_by_label("Aa").click();
    harness.run();
    let saved = harness.state().settings().options;
    assert!(saved.ignore_case && saved.whitespace == Whitespace::default());
}

#[test]
fn find_in_the_unified_view() {
    use anydiff_app::{Side, ViewMode};
    use egui::{Key, Modifiers};
    let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let left = text.replace("line 3\n", "gone here\n");
    let right = text.replace("line 3\n", "here now\n");
    let app = App::from_loaded(Loaded::Files(input("a.txt", &left), input("b.txt", &right)));
    let mut harness = start_harness(app, [900.0, 400.0]);
    harness
        .state_mut()
        .set_view_mode(anydiff_app::ViewMode::Unified);
    harness.run();
    let selected = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        assert_eq!(view.mode, ViewMode::Unified);
        let side = [Side::Left, Side::Right].map(|side| view.selected_text(side).to_string());
        (view.cursor().0, side)
    };
    // The removed line, then the added one, then the removed one again
    press(&mut harness, Modifiers::COMMAND, Key::F);
    type_text(&mut harness, "here");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(selected(&mut harness).1[0], "here");
    save(&mut harness, "find_unified");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(selected(&mut harness).1[1], "here");
    press(&mut harness, Modifiers::SHIFT, Key::Enter);
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.cursor(), (3, 9));
    // A match in hidden lines opens them, and comes on the screen.
    press(&mut harness, Modifiers::COMMAND, Key::A);
    type_text(&mut harness, "line 150");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(selected(&mut harness).0, 150);
    let view = harness.state_mut().file_view().unwrap();
    let top = view.unified_top();
    assert!((130.0..152.0).contains(&top), "{top}");
    save(&mut harness, "find_unified_hidden");
    // Side by side shows the same match.
    harness.state_mut().set_view_mode(ViewMode::SideBySide);
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.cursor(), (150, 8));
    let top = view.top_lines()[1];
    assert!((130.0..151.0).contains(&top), "{top}");
    // Esc closes the bars.
    assert!(harness.query_by_label("Match case").is_some());
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.query_by_label("Match case").is_none());
}

#[test]
fn a_file_that_gets_shorter_stays_in_view() {
    let repo = anydiff_testutil::TestRepo::new();
    let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
    repo.write("a", &text).write("b", &text);
    let file = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [900.0, 400.0]);
    open_from_start(&mut harness, &file("a"), &file("b"));
    harness.state_mut().file_view().unwrap().go_to_line(280, 0);
    harness.run();
    repo.write("b", "short\n");
    std::thread::sleep(Duration::from_millis(1100));
    for _ in 0..3 {
        harness.step();
    }
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.text(anydiff_app::Side::Right), "short\n");
    assert_eq!(view.top_lines()[1], 0.0);
}

#[test]
fn go_to_line() {
    let left: String = (1..=300).map(|i| format!("line {i}\n")).collect();
    let right = left.replace("line 150\n", "line 150 changed\n");
    let app = App::from_loaded(Loaded::Files(
        input("long.txt@HEAD", &left),
        input("long.txt", &right),
    ));
    let mut harness = start_harness(app, [1000.0, 420.0]);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, GO_TO_LINE);
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("200:3");
    harness.run();
    save(&mut harness, "go_to_bar");
    harness.key_press(egui::Key::Enter);
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.cursor_line(), 199);
    save(&mut harness, "go_to_line");
    // A line past the end goes to the last line.
    harness.key_press_modifiers(egui::Modifiers::COMMAND, GO_TO_LINE);
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("9999");
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(harness.state_mut().file_view().unwrap().cursor_line(), 299);
}

/// Opens a comparison through the start screen.
fn open_from_start(harness: &mut Harness<'_, App>, left: &str, right: &str) {
    let start = harness
        .state_mut()
        .start_screen()
        .expect("the start screen");
    start.left = left.to_string();
    start.right = right.to_string();
    harness.run();
    harness
        .get_by_label(&format!(
            "{}  Compare",
            egui_phosphor::regular::ARROWS_LEFT_RIGHT
        ))
        .click();
    wait_until_loaded(harness);
}

#[test]
fn history_panel_compares_each_commit_with_its_parent() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    let lines: String = (1..=12).map(|i| format!("line {i}\n")).collect();
    repo.write("a.txt", &lines);
    let added = repo.commit("Add a");
    repo.write("a.txt", &lines.replace("line 3\n", "line three\n"));
    let modified = repo.commit("Spell out three");
    repo.rename("a.txt", "b.txt");
    repo.write(
        "b.txt",
        &(lines.replace("line 3\n", "line three\n") + "line 13\n"),
    );
    let renamed = repo.commit("Rename to b");
    repo.write("b.txt", "local\n");
    let b = real(repo.path()).join("b.txt").display().to_string();

    let mut harness = start_harness(App::start(), [1300.0, 800.0]);
    open_from_start(&mut harness, &format!("{b}@HEAD"), &b);
    harness.get_by_label(icon::CLOCK_COUNTER_CLOCKWISE).click();
    wait_for_history(&mut harness);
    let panel = harness.state_mut().history().unwrap();
    assert!(panel.error.is_none(), "{:?}", panel.error);
    // The change of the file on disk, then the commits.
    assert_eq!(panel.entries().len(), 4);

    harness.get_by_label_contains("Rename to b").click();
    wait_until_loaded(&mut harness);
    let a = real(repo.path()).join("a.txt").display().to_string();
    assert_eq!(
        labels(&mut harness),
        format!("{a}@{}  vs  {b}@{}", &modified[..12], &renamed[..12])
    );
    save(&mut harness, "history");
    // The comparisons of the history are not recent comparisons.
    assert_eq!(harness.state().recents().len(), 1);

    // The commit that added the file is compared with no file.
    harness.get_by_label_contains("Add a").click();
    wait_until_loaded(&mut harness);
    assert!(harness.state().message().is_none());
    assert_eq!(
        labels(&mut harness),
        format!("{a}@{}^  vs  {a}@{}", &added[..12], &added[..12])
    );
    save(&mut harness, "history_added");

    harness.get_by_label(icon::CLOCK_COUNTER_CLOCKWISE).click();
    harness.run();
    assert!(harness.state_mut().history().is_none());
}

#[test]
fn pasted_text_replaces_a_side() {
    use anydiff_app::Side;
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.rs", "fn a() {}\n")
        .write("b.rs", "fn b() {}\n");
    let text = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 520.0]);
    open_from_start(&mut harness, &text("a.rs"), &text("b.rs"));

    harness
        .get_all_by_label(icon::FOLDER_OPEN)
        .next()
        .unwrap()
        .click();
    harness.run();
    harness.get_by_label("Pasted text").click();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::MultilineTextInput)
        .click();
    harness.run();
    harness.event(egui::Event::Paste("fn pasted() {}\n".to_string()));
    harness.run();
    save(&mut harness, "paste_dialog");
    harness.get_by_label("Replace").click();
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("Pasted text  vs  {}", text("b.rs"))
    );
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.text(Side::Left), "fn pasted() {}\n");
    assert!(!view.is_writable(Side::Left));
    save(&mut harness, "pasted");
    // Pasted text is not a recent comparison.
    assert_eq!(harness.state().recents().len(), 1);

    harness.get_by_label(icon::ARROWS_LEFT_RIGHT).click();
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  Pasted text", text("b.rs"))
    );
    assert_eq!(
        harness.state_mut().file_view().unwrap().text(Side::Right),
        "fn pasted() {}\n"
    );
    // A pasted right side has no history.
    assert!(
        harness
            .query_by_label(icon::CLOCK_COUNTER_CLOCKWISE)
            .is_none()
    );

    // The dialog of a pasted side starts with its text, and a file replaces it.
    harness
        .get_all_by_label(icon::FOLDER_OPEN)
        .nth(1)
        .unwrap()
        .click();
    harness.run();
    harness.get_by_label("File").click();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .click();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text(&text("a.rs"));
    harness.run();
    harness.get_by_label("Replace").click();
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", text("b.rs"), text("a.rs"))
    );
}

#[test]
fn unified_view_folds_unchanged_lines() {
    let left: String = (1..=300).map(|i| format!("line {i}\n")).collect();
    let right = left
        .replace("line 50\n", "line fifty\n")
        .replace("line 250\n", "line two hundred fifty\n");
    let mut app = App::from_loaded(Loaded::Files(
        input("long.txt@HEAD", &left),
        input("long.txt", &right),
    ));
    app.set_view_mode(anydiff_app::ViewMode::Unified);
    let mut harness = start_harness(app, [900.0, 420.0]);
    // Before the first change, between the changes and after the last one.
    let (rows, folds) = harness.state_mut().file_view().unwrap().unified_rows();
    assert_eq!(folds, 3);
    // fold, 3 lines, change, 3 lines, fold, 3 lines, change, 3 lines, fold.
    assert_eq!(rows, 1 + 3 + 2 + 3 + 1 + 3 + 2 + 3 + 1);
    save(&mut harness, "unified_folded");

    // A click on the first fold shows its lines.
    click(&mut harness, egui::pos2(400.0, 93.0));
    let (rows, folds) = harness.state_mut().file_view().unwrap().unified_rows();
    assert_eq!(folds, 2);
    assert_eq!(rows, 19 - 1 + 46);

    harness
        .get_by_label(egui_phosphor::regular::ARROWS_IN_LINE_VERTICAL)
        .click();
    harness.run();
    let (rows, folds) = harness.state_mut().file_view().unwrap().unified_rows();
    assert_eq!((rows, folds), (302, 0));
}

#[test]
fn side_by_side_collapses_unchanged_lines() {
    let left: String = (1..=300).map(|i| format!("line {i}\n")).collect();
    let right = left
        .replace("line 50\n", "line fifty\nand one more\n")
        .replace("line 250\n", "line two hundred fifty\n");
    let app = App::from_loaded(Loaded::Files(
        input("long.txt@HEAD", &left),
        input("long.txt", &right),
    ));
    let mut harness = start_harness(app, [900.0, 520.0]);
    let folds = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.collapsed_lines()
    };
    assert!(folds(&mut harness).is_empty());
    harness
        .get_by_label(egui_phosphor::regular::ARROWS_IN_LINE_VERTICAL)
        .click();
    harness.run();
    assert_eq!(folds(&mut harness), [(0, 46), (53, 193), (253, 47)]);
    save(&mut harness, "side_by_side_folded");

    // Down goes past the collapsed lines, and Up back over them.
    click(&mut harness, egui::pos2(700.0, 138.0));
    let line = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.cursor_line()
    };
    let first = line(&mut harness);
    assert!((46..52).contains(&first), "{first}");
    for _ in first..54 {
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
    }
    assert_eq!(line(&mut harness), 247);
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(line(&mut harness), 53);
    assert_eq!(folds(&mut harness).len(), 3);

    // Go to line opens the lines around it.
    let view = harness.state_mut().file_view().unwrap();
    view.go_to_line(100, 0);
    harness.run();
    assert_eq!(
        folds(&mut harness),
        [(0, 46), (53, 43), (103, 143), (253, 47)]
    );

    // Also if the cursor is on that line already.
    let view = harness.state_mut().file_view().unwrap();
    view.set_collapse(anydiff_app::Collapse {
        side_by_side: true,
        unified: true,
    });
    harness.run();
    assert_eq!(folds(&mut harness).len(), 3);
    harness.state_mut().file_view().unwrap().go_to_line(100, 0);
    harness.run();
    assert_eq!(folds(&mut harness).len(), 4);

    // A click on a collapsed run opens it.
    click(&mut harness, egui::pos2(300.0, 201.0));
    assert_eq!(folds(&mut harness), [(0, 46), (103, 143), (253, 47)]);
    save(&mut harness, "side_by_side_folds_opened");
}

#[test]
fn collapsed_lines_follow_edits() {
    let left: String = (1..=100).map(|i| format!("line {i}\n")).collect();
    let right = left.replace("line 50\n", "changed\n");
    let folder = anydiff_testutil::TestRepo::new();
    folder.write("a.txt", &left);
    let mut disk = input("a.txt", &left);
    disk.disk_path = Some(folder.path().join("a.txt"));
    disk.disk_bytes = Some(left.clone().into_bytes());
    let app = App::from_loaded(Loaded::Files(disk, input("b.txt", &right)));
    let mut harness = start_harness(app, [900.0, 520.0]);
    let view = harness.state_mut().file_view().unwrap();
    view.set_collapse(anydiff_app::Collapse {
        side_by_side: true,
        unified: true,
    });
    view.go_to_line(20, 0);
    harness.run();
    let folds = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.collapsed_lines()
    };
    assert_eq!(folds(&mut harness), [(0, 17), (24, 22), (53, 47)]);
    // The opened lines go down with a new line above them, and the change opens its own.
    harness.state_mut().file_view().unwrap().go_to_line(2, 0);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(folds(&mut harness), [(7, 11), (25, 22), (54, 47)]);
    for (width, wrap) in [(900.0, false), (600.0, true)] {
        harness.set_size(egui::vec2(width, 520.0));
        let view = harness.state_mut().file_view().unwrap();
        let display = anydiff_app::Display {
            wrap,
            ..view.display()
        };
        view.set_display(display);
        harness.run();
        save(&mut harness, if wrap { "folded_wrapped" } else { "folded" });
    }
}

#[test]
fn moved_lines_have_their_own_color() {
    let helper =
        "fn helper(value: usize) -> usize {\n    let twice = value * 2;\n    twice + 1\n}\n\n";
    let rest: String = (1..=12)
        .map(|i| format!("const C{i}: u32 = {i};\n"))
        .collect();
    let left = format!("{helper}{rest}");
    let right = format!("{rest}\n{helper}fn added() {{}}\n");
    let app = App::from_loaded(Loaded::Files(
        input("a.rs@HEAD", &left),
        input("a.rs", &right),
    ));
    let mut harness = start_harness(app, [1000.0, 480.0]);
    save(&mut harness, "moved_lines");
    // The menu of a moved line goes to its other place.
    right_click(&mut harness, egui::pos2(100.0, 140.0));
    save(&mut harness, "moved_lines_menu");
    harness.get_by_label_contains("Go to right line 14").click();
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.cursor(), (13, 0));
    view.mode = anydiff_app::ViewMode::Unified;
    harness.run();
    save(&mut harness, "moved_lines_unified");
}

#[test]
fn two_lines_aligned_by_hand() {
    let left = "start\nlet a = 1;\nlet b = 2;\nend\n";
    let right = "start\nlet b = 2;\nlet total = 0;\nend\n";
    let app = App::from_loaded(Loaded::Files(
        input("a.rs@HEAD", left),
        input("a.rs", right),
    ));
    let mut harness = start_harness(app, [900.0, 420.0]);
    let (first, second) = (139.0, 154.0);
    right_click(&mut harness, egui::pos2(100.0, first));
    save(&mut harness, "align_menu");
    harness.get_by_label_contains("Align line with").click();
    harness.run();
    harness.get_by_label("Click a line on the right side to align with left line 2");
    save(&mut harness, "align_waits");
    // Esc leaves it.
    harness.key_press(egui::Key::Escape);
    harness.run();
    click(&mut harness, egui::pos2(700.0, second));
    let aligned = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.aligned_lines().to_vec()
    };
    assert!(aligned(&mut harness).is_empty());

    right_click(&mut harness, egui::pos2(100.0, first));
    harness.get_by_label_contains("Align line with").click();
    harness.run();
    click(&mut harness, egui::pos2(700.0, second));
    assert_eq!(aligned(&mut harness), [(1, 2)]);
    save(&mut harness, "aligned");

    right_click(&mut harness, egui::pos2(100.0, first));
    harness.get_by_label_contains("Remove alignment").click();
    harness.run();
    assert!(aligned(&mut harness).is_empty());
}

/// Runs frames until every changed file of the folders has its line counts.
fn wait_for_line_counts(harness: &mut Harness<'_, App>, files: usize) -> Vec<(u32, u32)> {
    let start = Instant::now();
    loop {
        harness.run();
        let view = harness.state_mut().folder_view().unwrap();
        let counts: Vec<_> = (0..view.comparison.pairs.len())
            .filter_map(|index| view.line_counts(index))
            .map(|counts| (counts.added, counts.removed))
            .collect();
        if counts.len() == files {
            return counts;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{counts:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn files_of_folders_have_line_counts() {
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [900.0, 300.0]);
    let mut counts = wait_for_line_counts(&mut harness, 3);
    counts.sort_unstable();
    assert_eq!(counts, [(0, 1), (1, 0), (4, 7)]);
    save(&mut harness, "folder_line_counts");
    open_main_rs(&mut harness);
    save(&mut harness, "files_panel_line_counts");
}

#[test]
fn viewed_files_have_a_mark() {
    let repo = anydiff_testutil::TestRepo::new();
    for name in ["one.txt", "two.txt", "three.txt"] {
        repo.write(&format!("a/{name}"), "1\n");
        repo.write(&format!("b/{name}"), &format!("{name}\n"));
    }
    let dir = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 360.0]);
    open_from_start(&mut harness, &dir("a"), &dir("b"));
    wait_for_line_counts(&mut harness, 3);
    let viewed = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().folder_view().unwrap();
        view.viewed_text()
    };
    assert_eq!(viewed(&mut harness), None);
    // A file is viewed once it was on the screen.
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(shown_file(&mut harness).ends_with("one.txt"));
    harness.key_press_modifiers(egui::Modifiers::ALT, egui::Key::ArrowDown);
    harness.run();
    harness.get_by_label("2 of 3 viewed");
    save(&mut harness, "viewed_files_panel");

    // The menu takes the mark away, and gives it.
    row_menu(&mut harness, "one.txt");
    harness.get_by_label_contains("Mark as not viewed").click();
    harness.run();
    assert_eq!(viewed(&mut harness).as_deref(), Some("1 of 3 viewed"));
    row_menu(&mut harness, "two.txt");
    harness.get_by_label_contains("Mark as viewed").click();
    harness.run();
    assert_eq!(viewed(&mut harness).as_deref(), Some("2 of 3 viewed"));

    // A file that another program changed loses its mark when the folders are compared again.
    repo.write("b/two.txt", "changed\n");
    harness.key_press_modifiers(
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::Tab,
    );
    harness.run();
    for _ in 0..3 {
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
        harness.run();
        if !harness.state().shows_file() {
            break;
        }
    }
    assert!(!harness.state().shows_file());
    harness.key_press(egui::Key::F5);
    harness.step();
    wait_until_loaded(&mut harness);
    let start = Instant::now();
    while viewed(&mut harness).as_deref() != Some("1 of 3 viewed") {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
        harness.run();
    }
    save(&mut harness, "viewed_folders");
}

#[test]
fn find_in_the_files_of_folders() {
    use egui::{Key, Modifiers};
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [1100.0, 560.0]);
    press(&mut harness, Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
    type_text(&mut harness, "println");
    let wait = |harness: &mut Harness<'_, App>, text: &str| {
        let start = Instant::now();
        while harness.query_by_label(text).is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "{text}");
            std::thread::sleep(Duration::from_millis(20));
            harness.run();
        }
    };
    wait(&mut harness, "3 results in 1 file");
    save(&mut harness, "find_in_files");

    // A removed line is a line of the left side.
    harness.get_by_label_contains("Left line 17: ").click();
    harness.run();
    assert!(shown_file(&mut harness).ends_with("main.rs@HEAD"));
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.selected_text(Side::Left), "println");
    assert_eq!(view.cursor().0, 16);
    save(&mut harness, "find_in_files_opened");

    // The other matches open in the same tab, also in the unified view.
    harness.state_mut().file_view().unwrap().mode = anydiff_app::ViewMode::Unified;
    harness.run();
    harness.get_by_label_contains("Right line 14: ").click();
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.selected_text(Side::Right), "println");
    save(&mut harness, "find_in_files_unified");

    // Only the files that the filters show are searched.
    harness
        .state_mut()
        .folder_view()
        .unwrap()
        .set_name_filter("*.md");
    press(&mut harness, Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
    wait(&mut harness, "No results");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.query_by_label("No results").is_none());
}

#[test]
fn blame_shows_the_commits_of_the_lines() {
    let repo = anydiff_testutil::TestRepo::new();
    let first: String = (1..=12).map(|i| format!("line {i}\n")).collect();
    repo.write("a.txt", &first).commit("Add the file");
    let second = first.replace("line 4\n", "line four\n");
    repo.write("a.txt", &second)
        .commit("Write a number in letters");
    repo.write("a.txt", &second.replace("line 9\n", "line nine\n"));
    let path = repo.path().join("a.txt");
    let mut harness = start_harness(App::start(), [1100.0, 420.0]);
    let sides = [
        format!("{}@HEAD", path.display()),
        path.display().to_string(),
    ];
    open_from_start(&mut harness, &sides[0], &sides[1]);
    press(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::P,
    );
    type_text(&mut harness, "toggle blame");
    harness.key_press(egui::Key::Enter);
    let wait = |harness: &mut Harness<'_, App>| {
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(20));
            harness.run();
        }
    };
    wait(&mut harness);
    save(&mut harness, "blame");

    // The commit of a line is in its tooltip, and a click compares it in a new tab.
    let line_four = egui::pos2(640.0, 169.0);
    harness.hover_at(line_four);
    wait(&mut harness);
    harness.get_by_label("Write a number in letters");
    save(&mut harness, "blame_tooltip");
    let tabs = harness.state().tabs().0.len();
    // The new tab shows a spinner while it loads, and frames go on until then.
    harness.drag_at(line_four);
    harness.step();
    harness.drop_at(line_four);
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().tabs().0.len(), tabs + 1);
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.change_count(), 1);
    assert_eq!(view.text(Side::Right), second);
    save(&mut harness, "blame_commit");
}

#[test]
fn marks_and_results_follow_the_saved_files() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    for name in ["one.txt", "two.txt"] {
        repo.write(&format!("a/{name}"), "1\n2\n3\n");
        repo.write(&format!("b/{name}"), "1\n2\nneedle\n");
    }
    let dir = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 560.0]);
    open_from_start(&mut harness, &dir("a"), &dir("b"));
    wait_for_line_counts(&mut harness, 2);
    harness.key_press(Key::ArrowDown);
    harness.run();
    // Enter in the search does not open the selected file.
    press(&mut harness, Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
    type_text(&mut harness, "needle");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!(!harness.state().shows_file());
    let results = |harness: &mut Harness<'_, App>, text: &str| {
        let start = Instant::now();
        while harness.query_by_label(text).is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "{text}");
            std::thread::sleep(Duration::from_millis(20));
            harness.run();
        }
    };
    results(&mut harness, "2 results in 2 files");

    // A result goes to its text, also after an edit that moved it.
    let open = |harness: &mut Harness<'_, App>| {
        let rows: Vec<_> = harness.query_all_by_label("Right line 3: needle").collect();
        rows[0].click();
        harness.run();
        let view = harness.state_mut().file_view().unwrap();
        (view.cursor().0, view.selected_text(Side::Right).to_string())
    };
    assert_eq!(open(&mut harness), (2, "needle".to_string()));
    press(&mut harness, Modifiers::COMMAND, Key::Home);
    type_text(&mut harness, "x");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(open(&mut harness), (3, "needle".to_string()));

    // The results and the counts are of the saved file, which stays viewed.
    press(&mut harness, Modifiers::COMMAND, Key::S);
    results(&mut harness, "Right line 4: needle");
    let start = Instant::now();
    loop {
        let view = harness.state_mut().folder_view().unwrap();
        let counts = view.line_counts(0).unwrap();
        if (counts.added, counts.removed) == (2, 1) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{counts:?}");
        std::thread::sleep(Duration::from_millis(20));
        harness.run();
    }
    let viewed = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().folder_view().unwrap();
        view.viewed_text()
    };
    assert_eq!(viewed(&mut harness).as_deref(), Some("1 of 2 viewed"));

    // A file that is saved from the question about its edits is counted again too.
    press(&mut harness, Modifiers::COMMAND, Key::Home);
    type_text(&mut harness, "y");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    press(&mut harness, Modifiers::COMMAND, Key::W);
    harness.get_by_label("Save").click();
    harness.run();
    assert!(!harness.state().shows_file());
    let start = Instant::now();
    loop {
        let view = harness.state_mut().folder_view().unwrap();
        let counts = view.line_counts(0).unwrap();
        if (counts.added, counts.removed) == (3, 1) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{counts:?}");
        std::thread::sleep(Duration::from_millis(20));
        harness.run();
    }

    // The marks stay when the sides are swapped.
    harness
        .get_by_label(egui_phosphor::regular::ARROWS_LEFT_RIGHT)
        .click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(viewed(&mut harness).as_deref(), Some("1 of 2 viewed"));
}

/// A repository in a merge with a conflict in `both.txt`, `new.txt` and `gone.txt`.
fn repo_with_conflicts() -> anydiff_testutil::TestRepo {
    let repo = anydiff_testutil::TestRepo::new();
    let base: String = (1..=9).map(|i| format!("line {i}\n")).collect();
    repo.write("both.txt", &base)
        .write("gone.txt", "1\n2\n")
        .commit("base");
    repo.branch("side").checkout("side");
    repo.write(
        "both.txt",
        &base
            .replace("line 2\n", "side 2\n")
            .replace("line 8\n", "side 8\n"),
    )
    .write("new.txt", "side\n")
    .remove("gone.txt");
    repo.commit("side");
    repo.checkout("main");
    repo.write("both.txt", &base.replace("line 2\n", "main 2\n"))
        .write("new.txt", "main\n")
        .write("gone.txt", "1\nchanged\n");
    repo.commit("main");
    repo.git_fails(&["merge", "side"]);
    repo
}

#[test]
fn files_with_conflicts_open_as_merges() {
    let repo = repo_with_conflicts();
    // The working tree has other line breaks than the repository.
    let marked = repo.read("both.txt").replace('\n', "\r\n");
    repo.write("both.txt", &marked);
    // As if Git had written them
    let before = std::time::SystemTime::now() - Duration::from_secs(60);
    let file = std::fs::File::options()
        .write(true)
        .open(repo.path().join("both.txt"))
        .unwrap();
    file.set_modified(before).unwrap();
    drop(file);
    let mut harness = start_harness(App::start(), [1100.0, 420.0]);
    let ctx = harness.ctx.clone();
    let open = anydiff_app::Open {
        conflicts: Some(repo.path()),
        ..Default::default()
    };
    harness.state_mut().open_tab(open, &ctx);
    harness.run();
    for row in [
        "both.txt, both modified, Unresolved",
        "gone.txt, deleted by them, Unresolved",
        "new.txt, both added, Unresolved",
    ] {
        harness.get_by_label(row);
    }
    harness.get_by_label("Merge");
    harness.get_by_label("0 of 3 resolved");
    save(&mut harness, "conflicts");

    open_conflict(&mut harness, "both.txt");
    save(&mut harness, "conflict_merge");
    let view = harness.state_mut().file_view().unwrap();
    assert!(view.is_merge());
    assert_eq!((view.change_count(), view.conflicts()), (2, 1));
    assert!(view.text(Side::Left).contains("main 2\r\n"));
    assert!(view.text(Side::Right).contains("side 2\r\n"));
    view.take(0, Side::Left, false);
    view.reject(0, Side::Right);
    view.apply_non_conflicting();
    assert!(view.save_all());
    let result = repo.read("both.txt");
    assert!(result.contains("main 2\r\n") && result.contains("side 8\r\n"));

    // The panel beside the merge sees the file without markers.
    harness.run();
    harness.get_by_label("both.txt, both modified, Merged");
    let title = harness.state().tabs().0[0].clone();
    assert!(title.starts_with("Conflicts in "), "{title}");

    // The same file goes to its tab. The other ones open in new file tabs of the group.
    open_conflict(&mut harness, "both.txt");
    assert_eq!(harness.state().tabs().0, [&title, "both.txt"]);
    open_conflict(&mut harness, "new.txt");
    assert_eq!(
        harness.state().tabs(),
        (
            [&title, "both.txt", "new.txt"]
                .map(ToString::to_string)
                .to_vec(),
            2,
        )
    );
    let view = harness.state_mut().file_view().unwrap();
    assert!(view.is_merge());
    assert_eq!(view.result_text(), "");
    // A click in the panel opens a file too.
    harness.get_by_label_contains("gone.txt, ").click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().tabs().0.len(), 4);
    let view = harness.state_mut().file_view().unwrap();
    assert!(!view.is_merge());
    assert_eq!(view.text(Side::Left), "1\n2\n");
    assert_eq!(view.text(Side::Right), "1\nchanged\n");
    save(&mut harness, "conflict_deleted");

    // The keys go to the files before it and after it.
    press(&mut harness, egui::Modifiers::ALT, egui::Key::ArrowUp);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().tabs().1, 1);
    press(&mut harness, egui::Modifiers::ALT, egui::Key::ArrowDown);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().tabs().1, 3);

    // The list opens once. Closing its tab closes the files too.
    let open = anydiff_app::Open {
        conflicts: Some(repo.path()),
        ..Default::default()
    };
    harness.state_mut().open_tab(open, &ctx);
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), 4);
    assert_eq!(harness.state().tabs().1, 0);
    save(&mut harness, "conflicts_edited");
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::W);
    harness.get_by_label("Close the list of conflicts?");
    // Nothing was done in the merge of new.txt, so there is nothing to ask about.
    harness.get_by_label("Close all").click();
    harness.run();
    assert_eq!(harness.state().tabs().0, ["New comparison"]);
    press(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::T,
    );
    assert_eq!(harness.state().tabs().0, [title.as_str()]);
    // A list that is open already is not opened twice.
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::W);
    let open = anydiff_app::Open {
        conflicts: Some(repo.path()),
        ..Default::default()
    };
    harness.state_mut().open_tab(open, &ctx);
    harness.run();
    press(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::T,
    );
    assert_eq!(harness.state().tabs().0, [title.as_str()]);
    let session = harness.state().session_text();
    let mut later = start_harness(App::start(), [1100.0, 420.0]);
    let app = std::mem::replace(later.state_mut(), App::start());
    *later.state_mut() = app.with_session(&session, &later.ctx.clone());
    later.run();
    assert_eq!(later.state().tabs().0, [title]);
}

/// Waits until `git add` of a file in the list of conflicts ended.
fn wait_until_resolved(harness: &mut Harness<'_, App>, count: &str) {
    let start = Instant::now();
    while harness.query_by_label(count).is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "{count}");
        std::thread::sleep(Duration::from_millis(20));
        harness.run();
    }
}

#[test]
fn conflicts_are_marked_as_resolved() {
    let repo = repo_with_conflicts();
    let mut harness = open_conflicts(&repo);
    let button = format!("{}  Mark as resolved", egui_phosphor::regular::CHECK);
    let click = |harness: &mut Harness<'_, App>, label: &str| {
        harness.get_by_label(label).click();
        harness.run();
    };
    // A merge with every change decided is saved and added.
    open_conflict(&mut harness, "both.txt");
    let view = harness.state_mut().file_view().unwrap();
    view.apply_non_conflicting();
    view.take(0, Side::Left, false);
    harness.run();
    click(&mut harness, &button);
    harness.get_by_label("1 unresolved conflict. The file will be staged with conflict markers.");
    save(&mut harness, "conflict_question");
    click(&mut harness, "Cancel");
    harness
        .state_mut()
        .file_view()
        .unwrap()
        .reject(0, Side::Right);
    harness.run();
    click(&mut harness, &button);
    wait_until_resolved(&mut harness, "1 of 3 resolved");
    assert_eq!(repo.git(&["status", "--short", "both.txt"]), "M  both.txt");
    assert!(repo.read("both.txt").contains("main 2\n"));
    harness.get_by_label("both.txt, both modified, Resolved");
    harness.get_by_label(&format!(
        "{}  Resolved",
        egui_phosphor::regular::CHECK_CIRCLE
    ));
    save(&mut harness, "conflict_resolved");

    // A file with conflict markers needs an answer.
    let title = harness.state().tabs().0[0].clone();
    click(&mut harness, &title);
    harness.get_by_label_contains("new.txt, ").click();
    harness.run();
    click(&mut harness, &button);
    harness
        .get_by_label("Conflict markers in the file. The file in the working tree will be staged.");
    click(&mut harness, "Cancel");
    assert!(
        repo.git(&["status", "--short", "new.txt"])
            .starts_with("AA")
    );
    // The user deleted the file, as the other side did.
    std::fs::remove_file(repo.path().join("gone.txt")).unwrap();
    harness.get_by_label_contains("gone.txt, ").click();
    harness.run();
    click(&mut harness, &button);
    harness.get_by_label("File not in the working tree. Its deletion will be staged.");
    save(&mut harness, "conflicts_question");
    harness
        .get_all_by_label("Mark as resolved")
        .last()
        .unwrap()
        .click();
    harness.run();
    wait_until_resolved(&mut harness, "2 of 3 resolved");
    assert_eq!(repo.git(&["status", "--short", "gone.txt"]), "D  gone.txt");
    save(&mut harness, "conflicts_two_resolved");

    // The merge ended.
    repo.write("new.txt", "both\n");
    repo.git(&["add", "new.txt"]);
    repo.git(&["commit", "-q", "-m", "merge"]);
    click(&mut harness, egui_phosphor::regular::ARROW_CLOCKWISE);
    harness.get_by_label("No conflicts");
}

#[test]
fn another_program_resolves_a_conflict_that_was_saved() {
    let repo = repo_with_conflicts();
    let mut harness = open_conflicts(&repo);
    open_conflict(&mut harness, "both.txt");
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::S);
    let saved = repo.read("both.txt");
    let markers = "<<<<<<< ours\nmain 2\n=======\nside 2\n>>>>>>> theirs\n";
    assert!(saved.contains(markers), "{saved}");
    let wait_for = |harness: &mut Harness<'_, App>, text: &str| {
        let start = Instant::now();
        while !harness
            .state_mut()
            .file_view()
            .unwrap()
            .result_text()
            .contains(text)
        {
            assert!(start.elapsed() < Duration::from_secs(20), "{text}");
            std::thread::sleep(Duration::from_millis(50));
            harness.step();
        }
        harness.run();
    };
    // A line elsewhere leaves the conflict open, and is saved once.
    repo.write("both.txt", &format!("{saved}added\n"));
    wait_for(&mut harness, "added");
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!((view.unresolved(), view.conflicts()), (2, 1));
    assert!(view.result_text().contains("line 2\n"));
    view.apply_non_conflicting();
    assert!(view.save_all());
    assert_eq!(repo.read("both.txt"), format!("{saved}added\n"));
    // The conflict is resolved by hand in the file.
    let by_hand = format!("{saved}added\n").replace(markers, "by hand\n");
    repo.write("both.txt", &by_hand);
    wait_for(&mut harness, "by hand");
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.unresolved(), 0);
    assert_eq!(view.result_text(), by_hand);
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::S);
    assert_eq!(repo.read("both.txt"), by_hand);
}

/// The button of the toolbars that marks a conflict as resolved.
fn resolve_button() -> String {
    format!("{}  Mark as resolved", egui_phosphor::regular::CHECK)
}

fn click_label(harness: &mut Harness<'_, App>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

#[test]
fn a_conflict_of_spaces_is_not_resolved_by_the_options() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "x\nfoo bar\n").commit("base");
    repo.branch("side").checkout("side");
    repo.write("a.txt", "x\n  foo bar\n").commit("side");
    repo.checkout("main");
    repo.write("a.txt", "x\n\tfoo bar\n").commit("main");
    repo.git_fails(&["merge", "side"]);
    let marked = repo.read("a.txt");
    let options = anydiff_core::DiffOptions {
        whitespace: anydiff_core::Whitespace::Ignore,
        ..Default::default()
    };
    let mut harness = start_harness(App::start().with_options(options), [1100.0, 420.0]);
    let ctx = harness.ctx.clone();
    let open = anydiff_app::Open {
        conflicts: Some(repo.path()),
        ..Default::default()
    };
    harness.state_mut().open_tab(open, &ctx);
    harness.run();
    open_conflict(&mut harness, "a.txt");
    assert_eq!(harness.state_mut().file_view().unwrap().conflicts(), 1);
    // Nothing was chosen, so the file on disk counts.
    click_label(&mut harness, &resolve_button());
    harness
        .get_by_label("Conflict markers in the file. The file in the working tree will be staged.");
    click_label(&mut harness, "Cancel");
    assert_eq!(repo.read("a.txt"), marked);
    // The user resolves it in an editor, with the merge still open.
    repo.write("a.txt", "x\n by hand\n");
    click_label(&mut harness, &resolve_button());
    wait_until_resolved(&mut harness, "1 of 1 resolved");
    assert_eq!(repo.git(&["show", ":a.txt"]), "x\n by hand");
}

#[test]
fn a_conflict_that_is_over_is_not_staged() {
    let repo = repo_with_conflicts();
    let mut harness = open_conflicts(&repo);
    open_conflict(&mut harness, "gone.txt");
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::B);
    open_conflict(&mut harness, "both.txt");
    let view = harness.state_mut().file_view().unwrap();
    view.take(0, Side::Left, false);
    harness.run();
    repo.git(&["merge", "--abort"]);
    repo.write("gone.txt", "work\n").write("both.txt", "work\n");
    click_label(&mut harness, &resolve_button());
    harness.get_by_label("both.txt: the conflict has changed");
    for file in ["both.txt", "gone.txt"] {
        assert_eq!(repo.read(file), "work\n");
    }
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "");
}

#[test]
fn a_merge_of_the_last_step_of_a_rebase_does_not_resolve_the_next_one() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "base\n").commit("base");
    repo.branch("topic").checkout("topic");
    repo.write("a.txt", "one\n").commit("one");
    repo.write("a.txt", "two\n").commit("two");
    repo.checkout("main");
    repo.write("a.txt", "main\n").commit("main");
    repo.checkout("topic");
    repo.git_fails(&["rebase", "main"]);
    let mut harness = open_conflicts(&repo);
    open_conflict(&mut harness, "a.txt");
    let view = harness.state_mut().file_view().unwrap();
    view.take(0, Side::Left, false);
    view.reject(0, Side::Right);
    harness.run();
    repo.write("a.txt", "resolved\n");
    repo.git(&["add", "a.txt"]);
    repo.git_fails(&["-c", "core.editor=true", "rebase", "--continue"]);
    let marked = repo.read("a.txt");
    click_label(&mut harness, &resolve_button());
    harness.get_by_label("a.txt: the conflict has changed");
    assert_eq!(repo.read("a.txt"), marked);
    assert!(harness.query_by_label(&resolve_button()).is_none());
    // The merge with choices stays in its tab, and the new conflict opens in another.
    open_conflict(&mut harness, "a.txt");
    assert_eq!(harness.state().tabs().0.len(), 3);
    harness.get_by_label(&resolve_button());

    // The first conflict comes back, and so does its merge.
    repo.git(&["rebase", "--abort"]);
    repo.git_fails(&["rebase", "main"]);
    open_conflict(&mut harness, "a.txt");
    assert_eq!(harness.state().tabs().1, 1);
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!((view.text(Side::Right), view.unresolved()), ("one\n", 0));
}

#[test]
fn the_deletion_of_a_side_is_accepted() {
    let repo = repo_with_conflicts();
    let mut harness = open_conflicts(&repo);
    let button = format!("{}  Accept deletion", egui_phosphor::regular::TRASH);
    assert!(harness.query_by_label(&button).is_none());
    harness.get_by_label_contains("gone.txt, ").click();
    harness.run();
    save(&mut harness, "conflicts_deletion");
    click_label(&mut harness, &button);
    let question = "Deleted by them. The file in the working tree will be deleted.";
    harness.get_by_label(question);
    click_label(&mut harness, "Cancel");
    assert_eq!(repo.git(&["status", "--short", "gone.txt"]), "UD gone.txt");

    open_conflict(&mut harness, "both.txt");
    assert!(harness.query_by_label(&button).is_none());
    open_conflict(&mut harness, "gone.txt");
    click_label(&mut harness, &button);
    save(&mut harness, "conflict_deletion");
    click_label(&mut harness, "Delete permanently");
    assert!(!repo.path().join("gone.txt").exists());
    wait_until_resolved(&mut harness, "1 of 3 resolved");
    assert_eq!(repo.git(&["status", "--short", "gone.txt"]), "D  gone.txt");
    assert!(harness.query_by_label(&button).is_none());
}

#[test]
fn a_side_is_accepted_for_an_image_and_a_text() {
    let repo = anydiff_testutil::TestRepo::new();
    let image = |color: [u8; 4]| png_bytes(40, 24, move |x, _| if x < 20 { color } else { [9; 4] });
    let write = |bytes: &[u8]| std::fs::write(repo.path().join("logo.png"), bytes).unwrap();
    let (ours, theirs) = (image([200, 60, 40, 255]), image([40, 90, 200, 255]));
    write(&image([90, 160, 60, 255]));
    repo.write("a.txt", "base\n").write("b.txt", "base\n");
    repo.commit("base");
    repo.branch("side").checkout("side");
    write(&theirs);
    repo.write("a.txt", "side\n").write("b.txt", "side\n");
    repo.commit("side");
    repo.checkout("main");
    write(&ours);
    repo.write("a.txt", "main\n").write("b.txt", "main\n");
    repo.commit("main");
    repo.git_fails(&["merge", "side"]);
    // As if Git had written the merge a moment after the files
    let message = repo.path().join(".git/MERGE_MSG");
    let file = std::fs::File::options().write(true).open(message).unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    file.set_modified(later).unwrap();
    drop(file);
    let button = |side: usize| {
        let glyphs = [
            egui_phosphor::regular::ARROW_LEFT,
            egui_phosphor::regular::ARROW_RIGHT,
        ];
        format!(
            "{}  {}",
            glyphs[side],
            ["Accept ours", "Accept theirs"][side]
        )
    };

    let mut harness = open_conflicts(&repo);
    open_conflict(&mut harness, "logo.png");
    let start = Instant::now();
    while harness.query_by_label("Base").is_none() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
        harness.step();
    }
    harness.run();
    harness.get_by_label("Ours (main)");
    harness.get_by_label("Theirs (side)");
    save(&mut harness, "conflict_image");
    // Ours stays at the left.
    let swap = egui_phosphor::regular::ARROWS_LEFT_RIGHT;
    assert!(harness.query_by_label(swap).is_none());
    press(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::P,
    );
    type_text(&mut harness, "swap");
    harness.get_by_label("No matching commands");
    press(&mut harness, egui::Modifiers::NONE, egui::Key::Escape);
    click_label(&mut harness, &button(1));
    wait_until_resolved(&mut harness, "1 of 3 resolved");
    let read = |name: &str| std::fs::read(repo.path().join(name)).unwrap();
    assert_eq!(read("logo.png"), theirs);
    assert_eq!(repo.git(&["status", "--short", "logo.png"]), "M  logo.png");

    // The text that Git left is replaced at once.
    let title = harness.state().tabs().0[0].clone();
    click_label(&mut harness, &title);
    harness.get_by_label_contains("a.txt, ").click();
    harness.run();
    save(&mut harness, "conflicts_sides");
    click_label(&mut harness, &button(1));
    wait_until_resolved(&mut harness, "2 of 3 resolved");
    assert_eq!(repo.read("a.txt"), "side\n");

    // Work on the file is lost only after a question, also in a file that is older than the merge,
    // as a copied one.
    repo.write("b.txt", "by hand\n");
    harness.get_by_label_contains("b.txt, ").click();
    harness.run();
    click_label(&mut harness, &button(0));
    harness.get_by_label("Accept ours?");
    click_label(&mut harness, "Cancel");
    assert_eq!(repo.read("b.txt"), "by hand\n");
    click_label(&mut harness, &button(0));
    click_label(&mut harness, "Accept ours");
    wait_until_resolved(&mut harness, "3 of 3 resolved");
    assert_eq!(repo.read("b.txt"), "main\n");
}

#[test]
fn the_edits_of_a_merge_stay_if_git_cannot_take_a_side() {
    let repo = repo_with_conflicts();
    let mut harness = open_conflicts(&repo);
    open_conflict(&mut harness, "both.txt");
    let view = harness.state_mut().file_view().unwrap();
    view.take(0, Side::Left, false);
    harness.run();
    let title = harness.state().tabs().0[0].clone();
    let accept = |harness: &mut Harness<'_, App>| {
        click_label(harness, &title);
        harness.get_by_label_contains("both.txt, ").click();
        harness.run();
        let theirs = format!("{}  Accept theirs", egui_phosphor::regular::ARROW_RIGHT);
        click_label(harness, &theirs);
        harness.get_by_label("The edits of the open merge will be lost.");
        click_label(harness, "Accept theirs");
    };
    // Another Git command uses the index.
    let lock = repo.path().join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    accept(&mut harness);
    let start = Instant::now();
    while harness.query_by_label_contains("index.lock").is_none() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
        harness.run();
    }
    assert_eq!(harness.state().tabs().0, [title.as_str(), "both.txt"]);
    assert!(harness.state().has_unsaved_edits());
    std::fs::remove_file(&lock).unwrap();
    accept(&mut harness);
    wait_until_resolved(&mut harness, "1 of 3 resolved");
    assert_eq!(harness.state().tabs().0, [title.as_str()]);
    assert!(repo.read("both.txt").contains("side 2\n"));
}

#[test]
fn the_mode_of_the_accepted_side_is_staged() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.sh", "base\n").commit("base");
    repo.git(&["config", "core.fileMode", "false"]);
    repo.branch("side").checkout("side");
    repo.write("a.sh", "side\n");
    repo.git(&["add", "a.sh"]);
    repo.git(&["update-index", "--chmod=+x", "a.sh"]);
    repo.git(&["commit", "-q", "-m", "side"]);
    repo.checkout("main");
    repo.write("a.sh", "main\n").commit("main");
    repo.git_fails(&["merge", "side"]);
    let mut harness = open_conflicts(&repo);
    let theirs = format!("{}  Accept theirs", egui_phosphor::regular::ARROW_RIGHT);
    click_label(&mut harness, &theirs);
    wait_until_resolved(&mut harness, "1 of 1 resolved");
    assert!(repo.git(&["ls-files", "--stage"]).starts_with("100755 "));
}

#[test]
fn a_file_that_changes_after_it_was_resolved_is_added_again() {
    let repo = repo_with_conflicts();
    let mut harness = open_conflicts(&repo);
    repo.write("new.txt", "both\n");
    harness.get_by_label_contains("new.txt, ").click();
    harness.run();
    click_label(&mut harness, &resolve_button());
    wait_until_resolved(&mut harness, "1 of 3 resolved");
    for (text, status) in [
        ("another\n", "Merged"),
        ("<<<<<<< ours\n", "Unresolved"),
        ("the last one\n", "Merged"),
    ] {
        repo.write("new.txt", text);
        click_label(&mut harness, egui_phosphor::regular::ARROW_CLOCKWISE);
        harness.get_by_label(&format!("new.txt, both added, {status}"));
        harness.get_by_label("0 of 3 resolved");
    }
    click_label(&mut harness, &resolve_button());
    wait_until_resolved(&mut harness, "1 of 3 resolved");
    assert_eq!(repo.git(&["show", ":new.txt"]), "the last one");
}

#[test]
fn a_question_about_saving_goes_on_to_mark_the_conflict() {
    let repo = repo_with_conflicts();
    // As after `git stash pop`
    std::fs::remove_file(repo.path().join(".git/MERGE_MSG")).unwrap();
    let mut harness = open_conflicts(&repo);
    open_conflict(&mut harness, "both.txt");
    let view = harness.state_mut().file_view().unwrap();
    view.take(0, Side::Left, false);
    view.reject(0, Side::Right);
    view.apply_non_conflicting();
    harness.run();
    click_label(&mut harness, &resolve_button());
    click_label(&mut harness, "Cancel");
    assert!(
        repo.git(&["status", "--short", "both.txt"])
            .starts_with("UU")
    );
    click_label(&mut harness, &resolve_button());
    click_label(&mut harness, "Replace the file");
    wait_until_resolved(&mut harness, "1 of 3 resolved");
    assert!(
        repo.git(&["status", "--short", "both.txt"])
            .starts_with("M ")
    );

    // The swapped sides are still those of the conflict.
    open_conflict(&mut harness, "gone.txt");
    let swap = egui_phosphor::regular::ARROWS_LEFT_RIGHT;
    harness.get_by_label(swap).click();
    harness.step();
    wait_until_loaded(&mut harness);
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.text(Side::Left), "1\nchanged\n");
    harness.get_by_label(&resolve_button());
    let tabs = harness.state().tabs().0.len();
    open_conflict(&mut harness, "gone.txt");
    assert_eq!(harness.state().tabs().0.len(), tabs);
}

#[test]
fn a_merge_saved_with_a_conflict_is_not_resolved() {
    let repo = repo_with_conflicts();
    let mut harness = open_conflicts(&repo);
    open_conflict(&mut harness, "both.txt");
    let view = harness.state_mut().file_view().unwrap();
    view.apply_non_conflicting();
    assert!(view.save_all());
    assert_eq!(view.unresolved(), 1);
    // As Git writes it: the conflict has markers again, and the other change is applied.
    let text = repo.read("both.txt");
    let markers = "<<<<<<< ours\nmain 2\n=======\nside 2\n>>>>>>> theirs\n";
    assert!(text.contains(markers), "{text}");
    assert!(text.contains("side 8\n"));
    // A side that was taken does not resolve it. The merge stays open with its choices.
    let view = harness.state_mut().file_view().unwrap();
    view.take(0, Side::Left, false);
    assert!(view.save_all());
    assert_eq!(repo.read("both.txt"), text);
    harness.run();
    open_conflict(&mut harness, "both.txt");
    let view = harness.state_mut().file_view().unwrap();
    assert!(view.result_text().contains("main 2\n"));
    assert_eq!((view.unresolved(), view.is_dirty()), (1, false));

    harness.run();
    let (unresolved, merged) = (
        "both.txt, both modified, Unresolved",
        "both.txt, both modified, Merged",
    );
    harness.get_by_label(unresolved);
    // The file alone shows it too, as in a window that starts later.
    repo.write("both.txt", &text);
    let mut later = open_conflicts(&repo);
    later.get_by_label(unresolved);
    // Another text in the place of the conflict resolves it, also that of the base.
    repo.write("both.txt", &text.replace(markers, "line 2\n"));
    let refresh = egui_phosphor::regular::ARROW_CLOCKWISE;
    later.get_by_label(refresh).click();
    later.run();
    later.get_by_label(merged);
    // Ours as a whole, without the change of theirs at another place
    repo.git(&["checkout", "--ours", "both.txt"]);
    later.get_by_label(refresh).click();
    later.run();
    later.get_by_label(merged);
}

#[test]
fn the_headers_of_a_narrow_window_do_not_overlap() {
    let repo = repo_with_conflicts();
    for width in [640.0, 800.0, 1000.0, 1100.0, 1400.0, 1900.0] {
        let mut harness = open_conflicts(&repo);
        harness.set_size(egui::vec2(width, 420.0));
        open_conflict(&mut harness, "both.txt");
        save(&mut harness, &format!("header_{width}"));
        // The format of each side, and the name or the revision at its left
        let formats: Vec<egui::Rect> = harness
            .query_all_by_label_contains("UTF-8 \u{b7} LF")
            .map(|node| node.rect())
            .collect();
        let names = harness.query_all_by_label("both.txt");
        let chips = harness.query_all_by_label_contains(egui_phosphor::regular::GIT_COMMIT);
        let mut checked = 0;
        for node in names.chain(chips) {
            let rect = node.rect();
            // The header is under the toolbar, and the tab and the list are not in it.
            if formats
                .iter()
                .all(|format| (format.center().y - rect.center().y).abs() > 40.0)
            {
                continue;
            }
            checked += 1;
            for format in &formats {
                let over = rect.shrink(1.0).intersect(format.shrink(1.0));
                assert!(!over.is_positive(), "{width}: {rect:?} {format:?}");
            }
        }
        assert!(checked >= 3 || width < 900.0, "{width}: {checked}");
    }
}

#[test]
fn the_toolbars_of_a_narrow_window_use_every_row() {
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [640.0, 420.0]);
    harness.run();
    save(&mut harness, "toolbar_folders_640");
    // The swap button and the chips are in rows, and none is over the buttons at the right.
    let chip = harness.get_by_label_contains("Equal  ").rect();
    let search = harness
        .get_by_label(egui_phosphor::regular::MAGNIFYING_GLASS)
        .rect();
    assert!(
        chip.top() > search.bottom() || chip.right() < search.left(),
        "{chip:?} {search:?}"
    );
    assert!(chip.right() <= 640.0);

    harness.state_mut().folder_view().unwrap().open_request = Some((0, false));
    harness.run();
    let splitter = |harness: &mut Harness<'_, App>| {
        // The toolbar of the file starts where the panel of files ends.
        let button = harness.get_by_label(egui_phosphor::regular::SIDEBAR_SIMPLE);
        button.rect().left()
    };
    save(&mut harness, "toolbar_file_640");
    assert!(splitter(&mut harness) < 0.35 * 640.0);
    // A wider window brings back the width of the panel.
    harness.set_size(egui::vec2(1400.0, 420.0));
    harness.run();
    assert!(splitter(&mut harness) > 270.0);
    harness.set_size(egui::vec2(900.0, 420.0));
    harness.run();
    save(&mut harness, "toolbar_file_900");
    assert_eq!(harness.state().settings().files_panel_width, 280.0);
}

/// Opens the list of conflicts of a repository.
fn open_conflicts(repo: &anydiff_testutil::TestRepo) -> Harness<'static, App> {
    let mut harness = start_harness(App::start(), [1100.0, 420.0]);
    let ctx = harness.ctx.clone();
    let open = anydiff_app::Open {
        conflicts: Some(repo.path()),
        ..Default::default()
    };
    harness.state_mut().open_tab(open, &ctx);
    harness.run();
    harness
}

/// Opens a file of the list of conflicts, the first tab.
fn open_conflict(harness: &mut Harness<'_, App>, name: &str) {
    let title = harness.state().tabs().0[0].clone();
    harness.get_by_label(&title).click();
    harness.run();
    let row = format!("{name}, ");
    harness.get_by_label_contains(&row).click();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.step();
    wait_until_loaded(harness);
}

#[test]
fn conflicts_keep_the_encoding_and_ask_about_edits() {
    let repo = anydiff_testutil::TestRepo::new();
    let utf16 = |text: &str| -> Vec<u8> {
        let units = format!("\u{feff}{text}");
        units.encode_utf16().flat_map(u16::to_le_bytes).collect()
    };
    let write = |name: &str, bytes: &[u8]| std::fs::write(repo.path().join(name), bytes).unwrap();
    repo.write("base.txt", "1\n")
        .write(".gitattributes", "*.json -merge\n")
        .write("a.json", "base\n");
    write("both.txt", "\u{feff}base\n".as_bytes());
    repo.commit("base");
    repo.branch("side").checkout("side");
    repo.write("a.json", "side\n");
    write("both.txt", "\u{feff}side\n".as_bytes());
    write("wide.txt", &utf16("side\n"));
    write("bom.txt", "\u{feff}side\n".as_bytes());
    write("data.bin", b"side\0");
    repo.commit("side");
    repo.checkout("main");
    repo.write("a.json", "main\n");
    write("both.txt", "\u{feff}main\n".as_bytes());
    write("wide.txt", &utf16("main\n"));
    write("bom.txt", "\u{feff}main\n".as_bytes());
    write("data.bin", b"main\0");
    repo.commit("main");
    repo.git_fails(&["merge", "side"]);

    let mut harness = open_conflicts(&repo);
    // Git leaves ours without markers in a binary file and in one that it is told not to merge, so
    // they are not offered as resolved.
    harness.get_by_label("a.json, both modified, Unresolved");
    harness.get_by_label("data.bin, both added, Unresolved");
    let take_ours = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.take(0, Side::Left, false);
        view.reject(0, Side::Right);
        view.save_all()
    };
    open_conflict(&mut harness, "wide.txt");
    assert!(take_ours(&mut harness));
    let read = |name: &str| std::fs::read(repo.path().join(name)).unwrap();
    assert_eq!(read("wide.txt"), utf16("main\n"));
    open_conflict(&mut harness, "both.txt");
    assert!(take_ours(&mut harness));
    assert_eq!(read("both.txt"), "\u{feff}main\n".as_bytes());
    open_conflict(&mut harness, "data.bin");
    assert!(harness.state_mut().file_view().unwrap().binary().is_some());

    // A file that changed after the merge is not replaced without a question.
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    repo.write("bom.txt", "\u{feff}by hand\n");
    let file = std::fs::File::options()
        .write(true)
        .open(repo.path().join("bom.txt"))
        .unwrap();
    file.set_modified(later).unwrap();
    drop(file);
    harness
        .get_by_label(&harness.state().tabs().0[0].clone())
        .click();
    harness.run();
    harness
        .get_by_label(egui_phosphor::regular::ARROW_CLOCKWISE)
        .click();
    harness.run();
    open_conflict(&mut harness, "bom.txt");
    assert!(!take_ours(&mut harness));
    harness.run();
    assert_eq!(read("bom.txt"), "\u{feff}by hand\n".as_bytes());
    harness.get_by_label("Replace the file").click();
    harness.run();
    assert_eq!(read("bom.txt"), "\u{feff}main\n".as_bytes());
}

#[test]
fn the_next_conflict_of_a_rebase_opens_again() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("src/a.txt", "base\n").commit("base");
    repo.branch("topic").checkout("topic");
    repo.write("src/a.txt", "topic one\n").commit("one");
    repo.write("src/a.txt", "topic two\n").commit("two");
    repo.checkout("main");
    repo.write("src/a.txt", "main\n").commit("main");
    repo.checkout("topic");
    repo.git_fails(&["rebase", "main"]);
    let mut harness = open_conflicts(&repo);
    harness.ctx.set_theme(egui::Theme::Light);
    harness.run();
    harness.get_by_label("Rebase");
    save(&mut harness, "conflicts_rebase");
    open_conflict(&mut harness, "src/a.txt");
    let sides = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        [Side::Left, Side::Right].map(|side| view.text(side).to_string())
    };
    assert_eq!(sides(&mut harness), ["main\n", "topic one\n"]);
    repo.write("src/a.txt", "resolved\n");
    repo.git(&["add", "src/a.txt"]);
    repo.git_fails(&["-c", "core.editor=true", "rebase", "--continue"]);
    open_conflict(&mut harness, "src/a.txt");
    assert_eq!(sides(&mut harness), ["resolved\n", "topic two\n"]);
    assert_eq!(harness.state().tabs().0.len(), 2);

    // The same conflict after the merge was saved and the file has its markers again
    let marked = repo.read("src/a.txt");
    let view = harness.state_mut().file_view().unwrap();
    view.take(0, Side::Left, false);
    view.reject(0, Side::Right);
    assert!(view.save_all());
    harness.run();
    repo.write("src/a.txt", &marked);
    open_conflict(&mut harness, "src/a.txt");
    assert_eq!(harness.state_mut().file_view().unwrap().unresolved(), 1);
}

#[test]
fn folders_of_a_merge_show_the_conflicts() {
    use egui_phosphor::regular as icon;
    let repo = repo_with_conflicts();
    let mut harness = start_harness(App::start(), [1100.0, 420.0]);
    let sides = [
        format!("{}@HEAD", repo.path().display()),
        repo.path().display().to_string(),
    ];
    open_from_start(&mut harness, &sides[0], &sides[1]);
    let label = format!("{}  3 conflicts", icon::GIT_MERGE);
    let start = Instant::now();
    while harness.query_by_label(&label).is_none() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
        harness.run();
    }
    save(&mut harness, "folders_with_conflicts");
    harness.get_by_label(&label).click();
    harness.run();
    harness.get_by_label("0 of 3 resolved");
    assert_eq!(harness.state().tabs().0.len(), 2);
}

#[test]
fn folder_name_filter() {
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [900.0, 300.0]);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("*.md");
    harness.run();
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["CHANGELOG.md"]
    );
    // The arrow keys edit the filter, not the selection of the tree.
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    save(&mut harness, "folder_filter");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(
        harness
            .state_mut()
            .folder_view()
            .unwrap()
            .visible_paths()
            .len(),
        6
    );
}

#[test]
fn f5_compares_the_folders_again_and_keeps_the_filter() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.rs", "1\n")
        .write("a/two.rs", "2\n")
        .write("a/notes.md", "n\n")
        .write("b/one.rs", "1\n")
        .write("b/two.rs", "2\n")
        .write("b/notes.md", "N\n");
    let dir = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [900.0, 400.0]);
    open_from_start(&mut harness, &dir("a"), &dir("b"));
    harness
        .state_mut()
        .folder_view()
        .unwrap()
        .set_name_filter("*.rs");
    harness.run();
    assert!(
        harness
            .state_mut()
            .folder_view()
            .unwrap()
            .visible_paths()
            .is_empty()
    );

    repo.write("b/two.rs", "two\n");
    harness.key_press(egui::Key::F5);
    wait_until_loaded(&mut harness);
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["two.rs"]
    );
    // A refresh is not a new recent comparison.
    assert_eq!(harness.state().recents().len(), 1);
}

/// Opens the menu of a row of the folder view with a right click.
fn row_menu(harness: &mut Harness<'_, App>, label: &str) {
    let center = harness.get_by_label(label).rect().center();
    right_click(harness, center);
}

#[test]
fn a_question_about_a_file_is_about_no_other_file() {
    use egui::{Key, Modifiers};
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    for name in ["m.txt", "n.txt"] {
        repo.write(&format!("a/{name}"), "one\n");
        repo.write(&format!("b/{name}"), "two\n");
    }
    let dir = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 420.0]);
    open_from_start(&mut harness, &dir("a"), &dir("b"));

    // The keys do nothing to the folders under the question.
    row_menu(&mut harness, "n.txt");
    harness
        .get_by_label(&format!("{}  Copy to right", icon::ARROW_RIGHT))
        .click();
    harness.run();
    repo.write("a/a.txt", "new\n");
    press(&mut harness, Modifiers::NONE, Key::F5);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!(!harness.state().shows_file());
    harness.get_by_label("Copy").click();
    wait_until_loaded(&mut harness);
    assert_eq!(repo.read("b/n.txt"), "one\n");
    assert_eq!(repo.read("b/m.txt"), "two\n");
    assert!(!repo.path().join("b/a.txt").exists());

    // Two files in tabs, with edits in the second one: Ctrl+Tab stays on the question about it.
    for _ in 0..2 {
        press(&mut harness, Modifiers::NONE, Key::ArrowDown);
        press(&mut harness, Modifiers::NONE, Key::Enter);
        press(
            &mut harness,
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::Tab,
        );
        if harness.state().shows_file() {
            press(
                &mut harness,
                Modifiers::COMMAND | Modifiers::SHIFT,
                Key::Tab,
            );
        }
    }
    press(
        &mut harness,
        Modifiers::COMMAND | Modifiers::SHIFT,
        Key::Tab,
    );
    assert!(harness.state().shows_file());
    click(&mut harness, egui::pos2(950.0, 180.0));
    type_text(&mut harness, "x");
    let tabs = harness.state().tabs();
    press(&mut harness, Modifiers::COMMAND, Key::W);
    press(&mut harness, Modifiers::COMMAND, Key::Tab);
    press(&mut harness, Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    assert_eq!(harness.state().tabs(), tabs);
    harness.get_by_label("Discard").click();
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), tabs.0.len() - 1);
}

#[test]
fn the_tree_scrolls_to_the_row_that_the_arrows_select() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    for i in 0..60 {
        repo.write(&format!("a/f{i:02}.txt"), "1\n");
        repo.write(&format!("b/f{i:02}.txt"), "2\n");
    }
    let dir = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &dir("a"), &dir("b"));
    for key in [Key::ArrowDown, Key::ArrowUp] {
        for _ in 0..40 {
            press(&mut harness, Modifiers::NONE, key);
        }
        let selected = harness.state_mut().folder_view().unwrap().selected_pair();
        let name = format!("f{:02}.txt", selected.unwrap());
        assert!(tree_items(&mut harness).contains(&name), "{name}");
    }
}

#[test]
fn a_missing_file_goes_to_the_mapped_folder() {
    use anydiff_core::{CompareOptions, PathRules};
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/Plugins/Sim/x.cs", "x\n")
        .write("a/Plugins/Sim/y.cs", "y\n")
        .write("b/Sim/y.cs", "y\n")
        .write("b/Sim/z.cs", "z\n");
    let side = |name: &str| anydiff_core::Locator::disk(repo.path().join(name));
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    let open = anydiff_app::Open {
        sides: vec![side("a"), side("b")],
        compare: Some(CompareOptions {
            rules: PathRules {
                maps: vec![("Plugins/Sim".to_string(), "Sim".to_string())],
                ..PathRules::default()
            },
            ..CompareOptions::default()
        }),
        ..Default::default()
    };
    let ctx = harness.ctx.clone();
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(&mut harness);
    for (row, label) in [
        (
            "Plugins/Sim/x.cs",
            format!("{}  Copy to right", icon::ARROW_RIGHT),
        ),
        ("Sim/z.cs", format!("{}  Copy to left", icon::ARROW_LEFT)),
    ] {
        row_menu(&mut harness, row);
        harness.get_by_label(&label).click();
        harness.run();
        harness.get_by_label("Copy").click();
        wait_until_loaded(&mut harness);
    }
    assert_eq!(repo.read("b/Sim/x.cs"), "x\n");
    assert_eq!(repo.read("a/Plugins/Sim/z.cs"), "z\n");
    let view = harness.state_mut().folder_view().unwrap();
    assert!(view.visible_paths().is_empty());
}

#[test]
fn copy_and_delete_files_of_folders() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.rs", "1\n")
        .write("a/src/two.rs", "two\n")
        .write("a/src/three.rs", "3\n")
        .write("b/one.rs", "ONE\n")
        .write("b/extra.txt", "x\n");
    let dir = |name: &str| repo.path().join(name);
    let mut harness = start_harness(App::start(), [900.0, 360.0]);
    open_from_start(
        &mut harness,
        &dir("a").display().to_string(),
        &dir("b").display().to_string(),
    );

    // Copy the folder src from the left to the right.
    row_menu(&mut harness, "src/");
    save(&mut harness, "folder_menu");
    harness
        .get_by_label(&format!("{}  Copy to right", icon::ARROW_RIGHT))
        .click();
    harness.run();
    save(&mut harness, "folder_copy_dialog");
    harness.get_by_label("Copy").click();
    wait_until_loaded(&mut harness);
    assert_eq!(
        std::fs::read_to_string(dir("b/src/two.rs")).unwrap(),
        "two\n"
    );
    assert!(dir("b/src/three.rs").exists());
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["extra.txt", "one.rs"]
    );

    // Copy one file from the right to the left.
    row_menu(&mut harness, "one.rs");
    harness
        .get_by_label(&format!("{}  Copy to left", icon::ARROW_LEFT))
        .click();
    harness.run();
    harness.get_by_label("Copy").click();
    wait_until_loaded(&mut harness);
    assert_eq!(std::fs::read_to_string(dir("a/one.rs")).unwrap(), "ONE\n");

    // Deleting a file asks first, and Cancel keeps it. tests/trash.rs moves files to a Trash of its
    // own.
    let delete = format!("{}  Delete (right)", icon::TRASH);
    row_menu(&mut harness, "extra.txt");
    click_label(&mut harness, &delete);
    save(&mut harness, "folder_delete_dialog");
    click_label(&mut harness, "Cancel");
    assert!(dir("b/extra.txt").exists());
    repo.write("b/old/gone.rs", "g\n");
    harness.key_press(egui::Key::F5);
    harness.step();
    wait_until_loaded(&mut harness);
    for row in ["extra.txt", "old/"] {
        row_menu(&mut harness, row);
        click_label(&mut harness, &delete);
        harness.get_by_label("Delete permanently").click();
        wait_until_loaded(&mut harness);
    }
    assert!(!dir("b/extra.txt").exists() && !dir("b/old").exists());
    assert!(dir("b/one.rs").exists());
}

#[test]
fn open_and_show_are_offered_for_files_on_disk() {
    use egui_kittest::kittest::NodeT;
    use egui_phosphor::regular as icon;
    let enabled = |harness: &Harness<'_, App>, label: &str| {
        !harness.get_by_label(label).accesskit_node().is_disabled()
    };
    let open_left = format!("{}  Open left file", icon::ARROW_SQUARE_OUT);
    let manager = if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(windows) {
        "Explorer"
    } else {
        "file manager"
    };
    let show_right = format!("{}  Show right side in {manager}", icon::FOLDER_OPEN);

    // Folders on disk: the file can be opened on both sides.
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.rs", "1\n").write("b/one.rs", "2\n");
    let dir = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [900.0, 420.0]);
    open_from_start(&mut harness, &dir("a"), &dir("b"));
    row_menu(&mut harness, "one.rs");
    assert!(enabled(&harness, &open_left));
    assert!(enabled(&harness, &show_right));
    save(&mut harness, "folder_menu_open");

    // Folders from Git: nothing to open.
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [900.0, 420.0]);
    row_menu(&mut harness, "src/main.rs");
    assert!(!enabled(&harness, &open_left));
    assert!(!enabled(&harness, &show_right));
}

#[test]
fn tabs_hold_several_comparisons() {
    use egui::{Event, Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "a\n")
        .write("b.txt", "b\n")
        .write("c.txt", "c\n")
        .write("d.txt", "d\n");
    let text = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 360.0]);
    open_from_start(&mut harness, &text("a.txt"), &text("b.txt"));

    // Ctrl+T opens a tab with the start screen, with the sides of the tab before it.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::T);
    harness.run();
    let start = harness
        .state_mut()
        .start_screen()
        .expect("a new start screen");
    assert_eq!(start.sides(), [text("a.txt"), text("b.txt")]);
    let start = harness.state_mut().start_screen().unwrap();
    start.left.clear();
    start.right.clear();
    open_from_start(&mut harness, &text("c.txt"), &text("d.txt"));
    let (titles, active) = harness.state().tabs();
    assert_eq!(
        titles,
        [
            pair_title("a.txt", "b.txt").as_str(),
            pair_title("c.txt", "d.txt").as_str()
        ]
    );
    assert_eq!(active, 1);
    save(&mut harness, "tabs");
    harness
        .get_by_label(&format!("Close {}", pair_title("a.txt", "b.txt")))
        .hover();
    harness.run();
    save(&mut harness, "tabs_close_hover");

    // A click on a tab shows it.
    harness
        .get_by_label(pair_title("a.txt", "b.txt").as_str())
        .click();
    harness.run();
    assert_eq!(harness.state().tabs().1, 0);
    assert_eq!(
        labels(&mut harness),
        format!("{}  vs  {}", text("a.txt"), text("b.txt"))
    );
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Tab);
    harness.run();
    assert_eq!(harness.state().tabs().1, 1);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Tab);
    harness.run();
    assert_eq!(harness.state().tabs().1, 0);

    // Closing a tab with unsaved edits asks first.
    click(&mut harness, egui::pos2(800.0, 130.0));
    harness.event(Event::Text("x".to_string()));
    harness.run();
    assert!(harness.state().has_unsaved_edits());
    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), 2);
    harness.get_by_label("Discard").click();
    harness.run();
    let (titles, active) = harness.state().tabs();
    assert_eq!(titles, [pair_title("c.txt", "d.txt").as_str()]);
    assert_eq!(active, 0);
    assert_eq!(
        std::fs::read_to_string(repo.path().join("b.txt")).unwrap(),
        "b\n"
    );

    // Closing the last tab leaves an empty start screen.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    harness.run();
    let start = harness
        .state_mut()
        .start_screen()
        .expect("the start screen");
    assert_eq!(start.sides(), ["", ""]);
}

#[test]
fn files_without_a_visible_change_say_what_differs() {
    use egui_kittest::kittest::NodeT;
    let repo = anydiff_testutil::TestRepo::new();
    let write = |name: &str, bytes: &[u8]| std::fs::write(repo.path().join(name), bytes).unwrap();
    write("lf.txt", b"one\ntwo\n");
    write("same.txt", b"one\ntwo\n");
    write("crlf.txt", b"one\r\ntwo\r\n");
    write("bom.txt", b"\xef\xbb\xbfone\ntwo\n");
    write("both.txt", b"\xef\xbb\xbfone\r\ntwo\r\n");
    write("spaces.txt", b"  one\ntwo\n");
    write("changed.txt", b"one\nthree\n");
    write("empty.txt", b"");
    write("one.bin", b"a\0b");
    write("two.bin", b"a\0b");
    write("bad.txt", b"one\xff\xfe\xff two\x81\n");
    write("bad_too.txt", b"one\xff\xfe\xff two\x81\n");
    std::fs::create_dir(repo.path().join("a")).unwrap();
    std::fs::create_dir(repo.path().join("b")).unwrap();
    write("a/x.txt", b"x\n");
    write("b/x.txt", b"x\n");
    repo.commit("files");
    repo.git(&["update-index", "--chmod=+x", "lf.txt"]);
    repo.git(&["commit", "-q", "-m", "mode"]);
    let open = |left: &str, right: &str| {
        let mut harness = start_harness(App::start(), [1000.0, 300.0]);
        let side = |name: &str| {
            let path = repo.path().join(name).display().to_string();
            anydiff_core::Locator::parse(&path)
        };
        let open = anydiff_app::Open {
            sides: vec![side(left), side(right)],
            ..Default::default()
        };
        let ctx = harness.ctx.clone();
        harness.state_mut().open_tab(open, &ctx);
        wait_until_loaded(&mut harness);
        harness
    };
    let notice = |left: &str, right: &str, name: &str| {
        let mut harness = open(left, right);
        save(&mut harness, name);
        let found = [
            "Contents",
            "No file ",
            "Empty file ",
            "All files",
            "No visible",
        ]
        .into_iter()
        .flat_map(|start| harness.query_all_by_label_contains(start))
        .filter_map(|node| node.accesskit_node().value())
        .collect::<Vec<_>>();
        found.join("|")
    };
    for (left, right, text) in [
        ("lf.txt", "same.txt", "Contents are identical"),
        ("lf.txt", "changed.txt", ""),
        (
            "lf.txt",
            "crlf.txt",
            "Contents differ only in line endings (LF / CRLF)",
        ),
        (
            "lf.txt",
            "bom.txt",
            "Contents differ only in encoding (UTF-8 / UTF-8 with BOM)",
        ),
        (
            "both.txt",
            "lf.txt",
            "Contents differ only in line endings (CRLF / LF) and encoding (UTF-8 with BOM / UTF-8)",
        ),
        (
            "lf.txt@HEAD~1",
            "lf.txt@HEAD",
            "Contents are identical. File modes differ (100644 / 100755)",
        ),
        ("one.bin", "two.bin", "Contents are identical"),
        ("bad.txt", "bad_too.txt", "Contents are identical"),
        ("a", "b", "All files are equal"),
    ] {
        let name = format!("notice_{left}_{right}").replace(['.', '@', '~'], "_");
        assert_eq!(notice(left, right, &name), text, "{left} {right}");
    }

    // The bar follows the options and the edits.
    let mut harness = open("lf.txt", "spaces.txt");
    assert!(harness.query_by_label_contains("Contents").is_none());
    let view = harness.state_mut().file_view().unwrap();
    view.run(
        anydiff_app::commands::Command::IgnoreWhitespace,
        &egui::Context::default(),
    );
    harness.run();
    harness.get_by_label("Contents differ only in whitespace");
}

#[test]
fn ignore_case_and_ignored_lines_in_the_toolbar() {
    let left = "// built 1 May\nHello\nsame\nend\n";
    let right = "// built 2 May\nhello\nsame\nEND!\n";
    let app = App::from_loaded(Loaded::Files(input("a.txt", left), input("b.txt", right)));
    let mut harness = start_harness(app, [1200.0, 360.0]);
    assert_eq!(harness.state_mut().file_view().unwrap().change_count(), 2);

    harness.get_by_label("Aa").click();
    harness.run();
    // The first change is now the date line alone, the last one stays.
    assert_eq!(harness.state_mut().file_view().unwrap().change_count(), 2);

    harness.get_by_label(egui_phosphor::regular::FUNNEL).click();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .click();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("^// built");
    harness.run();
    save(&mut harness, "ignored_lines");
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.change_count(), 1);
    let options = view.options();
    assert!(options.ignore_case);
    assert_eq!(options.ignore_lines.unwrap().as_str(), "^// built");
    // The window keeps the options for the next comparison.
    assert_eq!(harness.state().settings().options, options);
}

fn png_bytes(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| image::Rgba(pixel(x, y)));
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn binary_input(label: &str, bytes: Vec<u8>) -> FileInput {
    FileInput {
        label: label.to_string(),
        path: label.into(),
        revision: None,
        content: Some(decode(bytes)),
        disk_path: None,
        disk_bytes: None,
        ..FileInput::default()
    }
}

#[test]
fn images_side_by_side_and_their_difference() {
    let gradient = |x: u32, y: u32| [(x * 4) as u8, (y * 5) as u8, 160, 255];
    let left = png_bytes(64, 48, gradient);
    let right = png_bytes(64, 48, |x, y| {
        if (20..36).contains(&x) && (10..22).contains(&y) {
            [250, 220, 40, 255]
        } else if x > 56 {
            [0, 0, 0, 0]
        } else {
            gradient(x, y)
        }
    });
    let app = App::from_loaded(Loaded::Files(
        binary_input("logo.png@HEAD", left),
        binary_input("logo.png", right),
    ));
    let mut harness = start_harness(app, [1000.0, 420.0]);
    let binary = harness.state_mut().file_view().unwrap().binary().unwrap();
    binary.wait();
    assert!(binary.has_images());
    assert_eq!(binary.differing_pixels(), Some(16 * 12 + 7 * 48));
    harness.run();
    save(&mut harness, "images");

    // The wheel zooms both images around the pointer, and a drag moves them.
    let scale = |harness: &mut Harness<'_, App>| {
        let binary = harness.state_mut().file_view().unwrap().binary().unwrap();
        binary.image_scale(1.0).unwrap()
    };
    assert_eq!(scale(&mut harness), 2.0);
    let center = egui::pos2(250.0, 260.0);
    harness.hover_at(center);
    harness.run();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 300.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    assert!(scale(&mut harness) > 8.0, "{}", scale(&mut harness));
    harness.drag_at(center);
    harness.step();
    harness.hover_at(center + egui::vec2(-120.0, -60.0));
    harness.step();
    harness.drop_at(center + egui::vec2(-120.0, -60.0));
    harness.run();
    save(&mut harness, "images_zoomed");
    harness.get_by_label("Actual size").click();
    harness.run();
    assert!((scale(&mut harness) - 1.0).abs() < 0.01);
    harness.get_by_label("Fit to window").click();
    harness.run();
    assert_eq!(scale(&mut harness), 2.0);

    // The line of the swipe view follows a drag.
    harness.get_by_label("Swipe").click();
    harness.run();
    for _ in 0..3 {
        harness.get_by_label("Zoom in").click();
        harness.run();
    }
    save(&mut harness, "image_swipe");
    let line = |harness: &mut Harness<'_, App>| {
        let binary = harness.state_mut().file_view().unwrap().binary().unwrap();
        binary.swipe_line()
    };
    assert_eq!(line(&mut harness), 0.5);
    let from = egui::pos2(500.0, 300.0);
    harness.hover_at(from);
    harness.step();
    harness.drag_at(from);
    harness.step();
    harness.hover_at(from + egui::vec2(60.0, 0.0));
    harness.step();
    harness.drop_at(from + egui::vec2(60.0, 0.0));
    harness.run();
    assert!(line(&mut harness) > 0.55, "{}", line(&mut harness));
    save(&mut harness, "image_swipe_moved");

    harness.get_by_label("Difference").click();
    harness.run();
    save(&mut harness, "image_difference");
    harness.get_by_label("Hex").click();
    harness.run();
    save(&mut harness, "image_hex");
}

#[test]
fn hex_view_of_binary_files() {
    let left: Vec<u8> = (0..200u32).map(|i| (i * 7 % 256) as u8).collect();
    let mut right = left.clone();
    right[3] = 0xff;
    right[40] = b'A';
    right.extend_from_slice(b"\0tail");
    let app = App::from_loaded(Loaded::Files(
        binary_input("data.bin@HEAD", left),
        binary_input("data.bin", right),
    ));
    let mut harness = start_harness(app, [1300.0, 300.0]);
    let binary = harness.state_mut().file_view().unwrap().binary().unwrap();
    binary.wait();
    assert_eq!(binary.mode, anydiff_app::binary_view::BinaryMode::Hex);
    assert_eq!(binary.differing_bytes(), 2 + 5);
    harness.run();
    save(&mut harness, "hex");
}

/// Paths of the rows of the panel of files, and of the folder view if it is on the screen.
fn tree_items(harness: &mut Harness<'_, App>) -> Vec<String> {
    use egui_kittest::kittest::NodeT;
    harness
        .query_all_by_role(egui::accesskit::Role::TreeItem)
        .filter_map(|node| node.accesskit_node().label())
        .collect()
}

/// Opens src/main.rs of the folder comparison of `folder_app`.
fn open_main_rs(harness: &mut Harness<'_, App>) {
    for _ in 0..4 {
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
    }
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(harness.state().shows_file());
}

/// The right side of the file on the screen.
fn shown_file(harness: &mut Harness<'_, App>) -> String {
    harness.state_mut().file_view().expect("a file").title()
}

#[test]
fn files_panel_beside_a_file_of_folders() {
    use egui::{Key, Modifiers};
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [1100.0, 360.0]);
    open_main_rs(&mut harness);
    // The panel lists the files, with the open one selected.
    assert_eq!(
        tree_items(&mut harness),
        [
            "src/",
            "src/parser/",
            "src/parser/new_name.rs",
            "src/main.rs",
            "CHANGELOG.md",
            "removed.txt"
        ]
    );
    assert_eq!(
        harness.state_mut().folder_view().unwrap().selected_pair(),
        harness
            .state_mut()
            .folder_view()
            .unwrap()
            .comparison
            .pairs
            .iter()
            .position(|p| p.path() == "src/main.rs")
    );
    save(&mut harness, "files_panel");

    // A click on a file opens it.
    harness.get_by_label("CHANGELOG.md").click();
    harness.run();
    let shown = shown_file(&mut harness);
    assert!(shown.contains("CHANGELOG.md"), "{shown}");

    // The filter of the panel; Esc clears it and keeps the file.
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .click();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("*.rs");
    harness.run();
    assert_eq!(
        tree_items(&mut harness),
        [
            "src/",
            "src/parser/",
            "src/parser/new_name.rs",
            "src/main.rs"
        ]
    );
    harness.key_press(Key::Escape);
    harness.run();
    assert!(harness.state().shows_file());
    assert_eq!(tree_items(&mut harness).len(), 6);

    // Ctrl+B hides and shows the panel, and the choice is a preference.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::B);
    harness.run();
    assert!(tree_items(&mut harness).is_empty());
    assert!(!harness.state().settings().files_panel);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::B);
    harness.run();
    assert_eq!(tree_items(&mut harness).len(), 6);
    assert!(harness.state().settings().files_panel);
}

#[test]
fn files_panel_asks_about_unsaved_edits() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.txt", "1\n")
        .write("a/two.txt", "2\n")
        .write("b/one.txt", "one\n")
        .write("b/two.txt", "two\n");
    let dir = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 360.0]);
    open_from_start(&mut harness, &dir("a"), &dir("b"));
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(shown_file(&mut harness).ends_with("one.txt"));
    click(&mut harness, egui::pos2(1000.0, 180.0));
    harness.event(egui::Event::Text("x".to_string()));
    harness.run();
    assert!(harness.state().has_unsaved_edits());

    harness.get_by_label("two.txt").click();
    harness.run();
    assert!(shown_file(&mut harness).ends_with("one.txt"));
    harness.get_by_label("Save").click();
    harness.run();
    assert!(shown_file(&mut harness).ends_with("two.txt"));
    assert_ne!(
        std::fs::read_to_string(repo.path().join("b/one.txt")).unwrap(),
        "one\n"
    );
}

#[test]
fn next_and_previous_file_of_folders() {
    use egui::{Key, Modifiers};
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [1100.0, 360.0]);
    open_main_rs(&mut harness);
    let changes = harness.state_mut().file_view().unwrap().change_count();
    assert!(changes > 1);

    harness.key_press_modifiers(Modifiers::ALT, Key::ArrowDown);
    harness.run();
    assert!(shown_file(&mut harness).contains("CHANGELOG.md"));
    // The previous file opens at its last change.
    harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    harness.run();
    assert!(shown_file(&mut harness).contains("main.rs"));
    assert_eq!(
        harness.state_mut().file_view().unwrap().current_change(),
        Some(changes - 1)
    );
    // F7 past the last change opens the next file, at its first change.
    harness.key_press(Key::F7);
    harness.run();
    assert!(shown_file(&mut harness).contains("CHANGELOG.md"));
    assert_eq!(
        harness.state_mut().file_view().unwrap().current_change(),
        Some(0)
    );
    // Shift+F7 before the first change opens the previous file.
    harness.key_press_modifiers(Modifiers::SHIFT, Key::F7);
    harness.run();
    assert!(shown_file(&mut harness).contains("main.rs"));
    // The panel follows the open file.
    let main = harness
        .state_mut()
        .folder_view()
        .unwrap()
        .comparison
        .pairs
        .iter()
        .position(|p| p.path() == "src/main.rs");
    assert_eq!(
        harness.state_mut().folder_view().unwrap().selected_pair(),
        main
    );
    // Before the first file, nothing changes.
    for _ in 0..3 {
        harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
        harness.run();
    }
    assert!(shown_file(&mut harness).contains("new_name.rs"));
}

#[test]
fn closed_tabs_open_again() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.txt", "1\n")
        .write("a/two.txt", "2\n")
        .write("b/one.txt", "one\n")
        .write("b/two.txt", "two\n")
        .write("c.txt", "c\n")
        .write("d.txt", "d\n");
    let path = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 360.0]);
    open_from_start(&mut harness, &path("a"), &path("b"));
    harness.key_press(Key::ArrowDown);
    harness.run();
    harness.key_press(Key::ArrowDown);
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(shown_file(&mut harness).ends_with("two.txt"));

    // A second tab with two files, closed first.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::T);
    harness.run();
    let start = harness.state_mut().start_screen().unwrap();
    start.left.clear();
    start.right.clear();
    open_from_start(&mut harness, &path("c.txt"), &path("d.txt"));
    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    harness.run();
    // The cross of the tab of the folders closes their file too, after a question.
    harness
        .get_by_label(&format!("Close {}", pair_title("a", "b")))
        .click();
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), 2);
    harness.get_by_label("Close all").click();
    harness.run();
    assert!(harness.state_mut().start_screen().is_some());

    // The tab closed last comes back first, in place of the empty start screen,
    // with the file of the folders that was open.
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().tabs().0.len(), 2);
    assert!(shown_file(&mut harness).ends_with("two.txt"));
    assert!(harness.state_mut().folder_view().is_some());
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
    wait_until_loaded(&mut harness);
    let (titles, active) = harness.state().tabs();
    assert_eq!(titles.len(), 3);
    assert_eq!(active, 2);
    assert_eq!(titles[2], pair_title("c.txt", "d.txt").as_str());
    // Nothing more to open.
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), 3);
}

#[test]
fn whitespace_tabs_and_scrolling_apart() {
    use anydiff_app::Display;
    let lines = |name: &str| {
        (0..200)
            .map(|i| format!("\t{name} {i}  end\n"))
            .collect::<String>()
    };
    let app = App::from_loaded(Loaded::Files(
        input("a.txt", &lines("left")),
        input("b.txt", &lines("right")),
    ));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    let display = Display {
        whitespace: true,
        tab_width: 8,
        ..Display::default()
    };
    harness
        .state_mut()
        .file_view()
        .unwrap()
        .set_display(display);
    harness.run();
    save(&mut harness, "whitespace");
    assert_eq!(harness.state().settings().display, display);

    // Each side scrolls on its own.
    let view = harness.state_mut().file_view().unwrap();
    view.set_display(Display {
        sync_scroll: false,
        ..display
    });
    harness.event(egui::Event::PointerMoved(egui::pos2(200.0, 200.0)));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, -10.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    let tops = harness.state_mut().file_view().unwrap().top_lines();
    assert!(tops[0] > 5.0, "{tops:?}");
    assert_eq!(tops[1], 0.0);
    // Scrolling together again aligns the right side with the left one.
    let view = harness.state_mut().file_view().unwrap();
    view.set_display(display);
    harness.run();
    let tops = harness.state_mut().file_view().unwrap().top_lines();
    // The alignment of the middle of the view rounds.
    assert!((tops[0] - tops[1]).abs() < 0.001, "{tops:?}");
}

#[test]
fn long_lines_wrap() {
    use anydiff_app::Display;
    let long = |word: &str| format!("let {} = 1;\n", vec![word; 40].join("_"));
    let mut left = String::from("fn main() {\n");
    let mut right = left.clone();
    left.push_str(&long("left"));
    right.push_str(&long("right"));
    for i in 0..60 {
        let line = format!("    line({i});\n");
        left.push_str(&line);
        right.push_str(&line);
    }
    left.push_str(&long("end"));
    right.push_str("}\n");
    let app = App::from_loaded(Loaded::Files(input("a.rs", &left), input("b.rs", &right)));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    let display = Display {
        wrap: true,
        ..Display::default()
    };
    harness
        .state_mut()
        .file_view()
        .unwrap()
        .set_display(display);
    for _ in 0..10 {
        harness.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    harness.run();
    save(&mut harness, "wrap");

    // A click on the second row of a wrapped line puts the cursor in that row.
    click(&mut harness, egui::pos2(60.0, 150.0));
    let (line, column) = harness.state_mut().file_view().unwrap().cursor();
    assert_eq!(line, 1);
    assert!((40..60).contains(&column), "{column}");

    // F7 brings the second change, at the end, into view on both sides.
    harness.key_press(egui::Key::F7);
    harness.run();
    harness.key_press(egui::Key::F7);
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.current_change(), Some(1));
    let tops = view.top_lines();
    assert!(tops[0] > 50.0 && tops[1] > 50.0, "{tops:?}");
    save(&mut harness, "wrap_end");

    // Without wrap, the same lines stay at the top: a row of the first change counts 3 more.
    let top = harness.state_mut().file_view().unwrap().top_lines()[1];
    harness
        .state_mut()
        .file_view()
        .unwrap()
        .set_display(Display::default());
    harness.run();
    let unwrapped = harness.state_mut().file_view().unwrap().top_lines()[1];
    assert!((unwrapped - (top - 4.0)).abs() <= 1.0, "{top} {unwrapped}");

    // The unified view wraps too.
    let view = harness.state_mut().file_view().unwrap();
    view.set_display(display);
    view.mode = anydiff_app::ViewMode::Unified;
    view.set_collapse(SHOW_ALL);
    harness.run();
    harness.key_press(egui::Key::F7);
    harness.run();
    save(&mut harness, "wrap_unified");
}

#[test]
fn a_very_long_line_wraps_by_itself() {
    let long = "x".repeat(3000);
    let left = format!("first\n{long}\nlast\n");
    let right = format!("first\n{long}y\nlast\n");
    let app = App::from_loaded(Loaded::Files(input("a.txt", &left), input("b.txt", &right)));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    harness.run();
    assert!(harness.state_mut().file_view().unwrap().wraps());
    // The preference stays as it was.
    assert!(!harness.state().settings().display.wrap);
    save(&mut harness, "auto_wrap");

    // Down goes to the next row of the screen, in the same long line.
    click_text(&mut harness, 60.0, 1);
    let (line, column) = harness.state_mut().file_view().unwrap().cursor();
    assert_eq!(line, 1, "{column}");
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    let (line, below) = harness.state_mut().file_view().unwrap().cursor();
    assert_eq!(line, 1);
    assert!(below > column + 20, "{column} {below}");
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(
        harness.state_mut().file_view().unwrap().cursor(),
        (1, column)
    );
}

/// Clicks a button and returns the text that the frame copied to the clipboard.
fn copied_by(harness: &mut Harness<'_, App>, label: &str) -> Option<String> {
    harness.get_by_label(label).click();
    harness.step();
    let copied =
        harness
            .output()
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            });
    harness.run();
    copied
}

#[test]
fn paths_are_copied_from_the_menus() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/src/one.rs", "1\n")
        .write("b/src/one.rs", "2\n");
    let dir = |name: &str| repo.path().join(name);
    let mut harness = start_harness(App::start(), [900.0, 420.0]);
    open_from_start(
        &mut harness,
        &dir("a").display().to_string(),
        &dir("b").display().to_string(),
    );
    row_menu(&mut harness, "src/one.rs");
    let relative = format!("{}  Copy relative path", icon::COPY);
    assert_eq!(
        copied_by(&mut harness, &relative).as_deref(),
        Some("src/one.rs")
    );
    row_menu(&mut harness, "src/one.rs");
    let right = format!("{}  Copy right path", icon::COPY);
    let expected = real(dir("b"))
        .join("src")
        .join("one.rs")
        .display()
        .to_string();
    assert_eq!(copied_by(&mut harness, &right), Some(expected.clone()));

    // The name of an open file has the same in its menu.
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(harness.state().shows_file());
    let names: Vec<_> = harness.query_all_by_label("one.rs").collect();
    let center = names[names.len() - 1].rect().center();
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
    let copy = format!("{}  Copy path", icon::COPY);
    assert_eq!(copied_by(&mut harness, &copy), Some(expected));
}

/// Right clicks at a point of the window.
fn right_click(harness: &mut Harness<'_, App>, pos: egui::Pos2) {
    harness.hover_at(pos);
    harness.run();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run();
}

#[test]
fn the_lines_of_a_change_are_copied_from_its_menu() {
    use egui_phosphor::regular as icon;
    let left = "same\nold one\nold two\nsame again\n";
    let right = "same\nnew one\nsame again\n";
    let app = App::from_loaded(Loaded::Files(input("a.txt", left), input("b.txt", right)));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    harness.run();
    save(&mut harness, "block_menu_before");
    let pos = text_pos(&mut harness, 200.0, 1);
    right_click(&mut harness, pos);
    save(&mut harness, "block_menu");
    let copy_left = format!("{}  Copy 2 left lines", icon::COPY);
    assert_eq!(
        copied_by(&mut harness, &copy_left).as_deref(),
        Some("old one\nold two\n")
    );
    let pos = text_pos(&mut harness, 700.0, 1);
    right_click(&mut harness, pos);
    let copy_right = format!("{}  Copy right line", icon::COPY);
    assert_eq!(
        copied_by(&mut harness, &copy_right).as_deref(),
        Some("new one\n")
    );
    // Outside a change, the menu has no lines to copy.
    let pos = text_pos(&mut harness, 200.0, 0);
    right_click(&mut harness, pos);
    assert!(harness.query_by_label(&copy_left).is_none());
}

#[test]
fn the_differences_are_copied_as_a_patch_for_git() {
    use egui_phosphor::regular as icon;
    let copy = format!("{}  Copy as patch", icon::COPY);
    let repo = anydiff_testutil::TestRepo::new();
    let old = "1\n2\n3\n4\n5\n6\n7\n8\n";
    let new = old.replace('5', "five");
    repo.write("dir/a b.txt", old);
    repo.commit("first");
    repo.write("dir/a b.txt", &new).write("new.txt", "new\n");
    let path = |name: &str| repo.path().join(name).display().to_string();
    let file = path("dir/a b.txt");
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &format!("{file}@HEAD"), &file);
    right_click(&mut harness, egui::pos2(200.0, 150.0));
    save(&mut harness, "patch_menu");
    let patch = copied_by(&mut harness, &copy).unwrap();
    assert!(
        patch.starts_with("--- a/dir/a b.txt\t\n+++ b/dir/a b.txt\t\n@@ -2,7 +2,7 @@\n"),
        "{patch}"
    );
    // The unified view has the same menu.
    harness
        .state_mut()
        .set_view_mode(anydiff_app::ViewMode::Unified);
    harness.run();
    right_click(&mut harness, egui::pos2(300.0, 150.0));
    assert_eq!(copied_by(&mut harness, &copy).as_ref(), Some(&patch));
    let apply = |patch: &str| {
        repo.write("p.patch", patch);
        repo.git(&["apply", "p.patch"]);
    };
    repo.write("dir/a b.txt", old);
    apply(&patch);
    assert_eq!(repo.read("dir/a b.txt"), new);

    // A file that only one side has is added or deleted.
    let null = if cfg!(windows) { "nul" } else { "/dev/null" };
    for (left, right, exists) in [
        (path("new.txt"), null, false),
        (null.into(), &path("new.txt"), true),
    ] {
        repo.write("new.txt", "new\n");
        let mut harness = start_harness(App::start(), [1000.0, 420.0]);
        open_from_start(&mut harness, &left, right);
        let patch = harness.state_mut().file_view().unwrap().patch().unwrap();
        if exists {
            std::fs::remove_file(repo.path().join("new.txt")).unwrap();
        }
        apply(&patch);
        assert_eq!(repo.path().join("new.txt").exists(), exists, "{patch}");
    }
}

#[test]
fn a_patch_changes_the_left_file() {
    let repo = anydiff_testutil::TestRepo::new();
    let outside = anydiff_testutil::TestRepo::new();
    std::fs::remove_dir_all(outside.path().join(".git")).unwrap();
    let block = "a\nb\nc\nd\ne\nf\n";
    let left = format!("top\n{block}mid\n{block}end\n").into_bytes();
    let right = format!("top\n{}mid\n{block}end\n", block.replace("c\n", "c\nX\n")).into_bytes();
    let bom = |text: &str| [&b"\xef\xbb\xbf"[..], text.as_bytes()].concat();
    let ansi = |text: &str| text.chars().map(|c| c as u8).collect::<Vec<u8>>();
    let (inside, other) = (repo.path(), outside.path());
    let cases = [
        // Two files of a repository, where the patch would also apply to the right one
        (inside.join("a.txt"), inside.join("b.txt"), &left, &right),
        // A file and a copy of it outside the repository
        (inside.join("d/f.txt"), other.join("f.txt"), &left, &right),
        (
            inside.join("bom.txt"),
            inside.join("bom2.txt"),
            &bom("one\ntwo\n"),
            &bom("one\nTWO\n"),
        ),
        // Lines added and removed at the top, next to the BOM
        (
            inside.join("bom3.txt"),
            inside.join("bom4.txt"),
            &bom("1\n2\n3\n"),
            &bom("x\n1\n2\n3\n"),
        ),
        (
            inside.join("bom5.txt"),
            inside.join("bom6.txt"),
            &bom("1\n2\n3\n"),
            &bom("2\n3\n"),
        ),
        (
            inside.join("ascii.txt"),
            inside.join("ascii2.txt"),
            &ansi("one\n"),
            &ansi("one\nperch\u{e9} no\n"),
        ),
        (
            inside.join("ansi \u{e8}.txt"),
            inside.join("ansi2.txt"),
            &ansi("citt\u{e0}\nperch\u{e9}\n"),
            &ansi("citt\u{e0}\nperch\u{e9} no\ncos\u{ec}\n"),
        ),
    ];
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    let mut open = |left: &std::path::Path, right: &std::path::Path| {
        let open = anydiff_app::Open {
            sides: vec![
                anydiff_core::Locator::disk(left),
                anydiff_core::Locator::disk(right),
            ],
            ..Default::default()
        };
        let ctx = harness.ctx.clone();
        harness.state_mut().open_tab(open, &ctx);
        wait_until_loaded(&mut harness);
        let view = harness.state_mut().file_view().unwrap();
        let patch = view.patch().unwrap();
        let bytes = view.patch_bytes(&patch);
        (patch, bytes)
    };
    for (left_path, right_path, left, right) in cases {
        for (path, bytes) in [(&left_path, left), (&right_path, right)] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let (patch, (bytes, missing)) = open(&left_path, &right_path);
        assert_eq!(missing, None);
        std::fs::write(inside.join("p.patch"), bytes).unwrap();
        repo.git(&["apply", "p.patch"]);
        assert_eq!(&std::fs::read(&left_path).unwrap(), right, "{patch}");
        assert_eq!(&std::fs::read(&right_path).unwrap(), right, "{patch}");
    }

    // A left file in no repository, such as that of git difftool, gives the name to the right one.
    std::fs::write(other.join("temporary"), &left).unwrap();
    std::fs::write(inside.join("d/f.txt"), &right).unwrap();
    let (patch, _) = open(&other.join("temporary"), &inside.join("d/f.txt"));
    assert!(
        patch.starts_with("--- a/d/f.txt\n+++ b/d/f.txt\n"),
        "{patch}"
    );
}

#[test]
fn a_patch_of_a_link_and_of_a_new_file_of_a_folder() {
    let repo = anydiff_testutil::TestRepo::new();
    let path = |name: &str| repo.path().join(name).display().to_string();
    let patch_of = |left: &str, right: &str| {
        let mut harness = start_harness(App::start(), [1000.0, 420.0]);
        open_from_start(&mut harness, left, right);
        harness.state_mut().file_view().unwrap().patch().unwrap()
    };
    // Git makes the links in its index alone, as only some users of Windows can make them.
    for target in ["old.txt", "new.txt"] {
        repo.write("target", target);
        let id = repo.git(&["hash-object", "-w", "target"]);
        let entry = format!("120000,{id},link");
        repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
        repo.git(&["commit", "-q", "-m", target]);
    }
    let link = path("link");
    let patch = patch_of(&format!("{link}@HEAD~1"), &format!("{link}@HEAD"));
    repo.git(&["reset", "-q", "HEAD~1"]);
    repo.write("p.patch", &patch);
    repo.git(&["apply", "--cached", "p.patch"]);
    let entry = repo.git(&["ls-files", "-s", "link"]);
    assert!(entry.starts_with("120000"), "{entry}");
    assert_eq!(repo.git(&["cat-file", "-p", ":link"]), "new.txt");

    // The patch makes a file of the right folder in its place in the left one.
    repo.write("old/same.txt", "1\n")
        .write("new/same.txt", "1\n")
        .write("new/sub/add.txt", "new\n");
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &path("old"), &path("new"));
    for key in [egui::Key::ArrowDown, egui::Key::ArrowDown, egui::Key::Enter] {
        harness.key_press(key);
        harness.run();
    }
    let patch = harness.state_mut().file_view().unwrap().patch().unwrap();
    repo.write("p.patch", &patch);
    repo.git(&["apply", "p.patch"]);
    assert_eq!(repo.read("old/sub/add.txt"), "new\n");
}

#[test]
fn the_text_has_the_keyboard_again_after_a_window_closes() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "one\n").write("b", "two\n");
    let mut harness = start_harness(App::start(), [1000.0, 640.0]);
    open_and_edit(&mut harness, repo.path().join("a"), repo.path().join("b"));
    let palette = Modifiers::COMMAND | Modifiers::SHIFT;
    for (i, (modifiers, key)) in [
        (Modifiers::COMMAND, Key::Comma),
        (palette, Key::P),
        (Modifiers::NONE, Key::F1),
    ]
    .into_iter()
    .enumerate()
    {
        press(&mut harness, modifiers, key);
        press(&mut harness, Modifiers::NONE, Key::Escape);
        type_text(&mut harness, &i.to_string());
    }
    // A click on Find in the palette gives the keyboard to its field.
    press(&mut harness, palette, Key::P);
    type_text(&mut harness, "find");
    harness.get_by_label("Find").click();
    harness.run();
    type_text(&mut harness, "7");
    let view = harness.state_mut().file_view().unwrap();
    assert!(!view.text(Side::Right).contains('7'));
    press(&mut harness, Modifiers::NONE, Key::Escape);
    // The button of the title bar opens the settings too.
    click_label(&mut harness, egui_phosphor::regular::GEAR);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    type_text(&mut harness, "3");
    let view = harness.state_mut().file_view().unwrap();
    assert!(
        view.text(Side::Right).contains("x0123"),
        "{}",
        view.text(Side::Right)
    );
}

#[test]
fn settings_apply_to_every_tab() {
    use egui::{Key, Modifiers};
    use egui_phosphor::regular as icon;
    let text = |name: &str| input(name, "one\ttab\n");
    let app = App::from_loaded(Loaded::Files(text("a.txt"), text("b.txt")));
    let mut harness = start_harness(app, [1000.0, 640.0]);
    press(&mut harness, Modifiers::COMMAND, Key::T);
    press(&mut harness, Modifiers::COMMAND, Key::Comma);
    harness.get_by_label("Show whitespace").click();
    harness.run();
    harness.get_by_label("8").click();
    harness.run();
    harness.get_by_label("Reopen tabs on startup").click();
    harness.run();
    harness.get_by_label("Dark").click();
    harness.run();
    // The window has the Larger text button, and the title bar another plus.
    let larger = harness.get_all_by_label(icon::PLUS).last().unwrap();
    larger.click();
    harness.run();
    save(&mut harness, "settings_dark");
    harness.get_by_label("Light").click();
    harness.run();
    save(&mut harness, "settings_light");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.query_by_label("Show whitespace").is_none());
    let settings = harness.state().settings();
    assert_eq!(settings.theme, egui::ThemePreference::Light);
    assert_eq!(settings.zoom, 1.1);
    assert!(settings.restore_tabs);

    // The first tab was open before the change.
    press(&mut harness, Modifiers::COMMAND, Key::Tab);
    let display = harness.state_mut().file_view().unwrap().display();
    assert!(display.whitespace);
    assert_eq!(display.tab_width, 8);
    assert!(display.sync_scroll);
    // The gear opens the settings, and the same keys close them.
    harness.get_by_label(icon::GEAR).click();
    harness.run();
    assert!(harness.query_by_label("Show whitespace").is_some());
    press(&mut harness, Modifiers::COMMAND, Key::Comma);
    assert!(harness.query_by_label("Show whitespace").is_none());
}

#[test]
fn the_font_of_the_text_is_chosen_in_the_settings() {
    use egui::{Key, Modifiers};
    use egui_kittest::kittest::NodeT;
    let app = App::from_loaded(Loaded::Files(
        input("main.rs@HEAD~1", LEFT),
        input("main.rs", RIGHT),
    ));
    let mut harness = start_harness(app, [1100.0, 560.0]);
    // The names of the fonts can have any character.
    harness.ctx.add_font_provider(std::sync::Arc::new(
        egui_system_font_provider::SystemFontProvider::new(),
    ));
    press(&mut harness, Modifiers::COMMAND, Key::Comma);
    // The list of the fonts loads on a thread.
    let open_list = |harness: &mut Harness<'_, App>, font: &str| {
        let label = format!("Font: {font}");
        let start = Instant::now();
        while harness.get_by_label(&label).accesskit_node().is_disabled() {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(50));
            harness.run();
        }
        harness.get_by_label(&label).click();
        harness.run();
    };
    open_list(&mut harness, "Default");
    save(&mut harness, "settings_fonts");
    // The fonts of the system that runs the test, if it has any.
    let Some(name) = ["Courier New", "Consolas", "Menlo", "DejaVu Sans Mono"]
        .into_iter()
        .find(|name| harness.query_by_label(name).is_some())
    else {
        return;
    };
    harness.get_by_label(name).click();
    harness.run();
    let font = harness.state().settings().text_font.expect("the font");
    assert_eq!(font.name, name);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    save(&mut harness, "text_font");

    // The font of the system comes back.
    press(&mut harness, Modifiers::COMMAND, Key::Comma);
    open_list(&mut harness, name);
    harness.get_by_label("Default").click();
    harness.run();
    assert_eq!(harness.state().settings().text_font, None);
}

/// Types in the field that has the keyboard.
fn type_text(harness: &mut Harness<'_, App>, text: &str) {
    harness.event(egui::Event::Text(text.to_string()));
    harness.run();
}

#[test]
fn shortcuts_sheet_and_command_palette() {
    use egui::{Key, Modifiers};
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [1000.0, 520.0]);
    open_main_rs(&mut harness);

    // F1 shows the keys; Esc closes the sheet and leaves the file open.
    harness.key_press(Key::F1);
    harness.run();
    assert!(harness.query_all_by_label("Keyboard shortcuts").count() > 0);
    save(&mut harness, "shortcuts");
    harness.key_press(Key::Escape);
    harness.run();
    assert_eq!(harness.query_all_by_label("Keyboard shortcuts").count(), 0);
    assert!(harness.state().shows_file());
    // The question mark of the title bar shows it too.
    harness
        .get_by_label(egui_phosphor::regular::QUESTION)
        .click();
    harness.run();
    assert!(harness.query_all_by_label("Keyboard shortcuts").count() > 0);
    harness.key_press(Key::Escape);
    harness.run();
    assert_eq!(harness.query_all_by_label("Keyboard shortcuts").count(), 0);

    // The palette runs a command found by name, with Enter.
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    harness.run();
    type_text(&mut harness, "unified");
    save(&mut harness, "palette");
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.query_by_label("Unified view").is_none());
    assert_eq!(
        harness.state_mut().file_view().unwrap().mode,
        anydiff_app::ViewMode::Unified
    );
    assert!(harness.state().shows_file());

    // Down chooses the next command found, and Esc closes the palette, not the file.
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    harness.run();
    type_text(&mut harness, "file");
    harness.key_press(Key::Escape);
    harness.run();
    assert!(harness.state().shows_file());

    // A command of the folders: show them, then collapse all folders.
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    harness.run();
    type_text(&mut harness, "show folder comparison");
    harness.key_press(Key::Enter);
    harness.run();
    assert!(!harness.state().shows_file());
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    harness.run();
    type_text(&mut harness, "collapse all");
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["src/", "CHANGELOG.md", "removed.txt"]
    );
}

#[test]
fn the_tabs_of_the_last_session_open_again() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.txt", "1\n")
        .write("a/two.txt", "2\n")
        .write("b/one.txt", "one\n")
        .write("b/two.txt", "two\n")
        .write("c.txt", "c\n")
        .write("d.txt", "d\n");
    let path = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 360.0]);
    open_from_start(&mut harness, &path("c.txt"), &path("d.txt"));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::T);
    harness.run();
    let start = harness.state_mut().start_screen().unwrap();
    start.left.clear();
    start.right.clear();
    open_from_start(&mut harness, &path("a"), &path("b"));
    for key in [egui::Key::ArrowDown, egui::Key::ArrowDown, egui::Key::Enter] {
        harness.key_press(key);
        harness.run();
    }
    assert!(shown_file(&mut harness).ends_with("two.txt"));
    let text = harness.state().session_text();
    assert!(text.starts_with("active 1\n"), "{text}");

    // A new window opens both tabs, with the file of the folders, and shows the second one.
    let app = App::start().with_session(&text, &egui::Context::default());
    // Tabs that still load, or were never shown, are kept as they are.
    assert_eq!(app.session_text(), text);
    let mut harness = start_harness(app, [1100.0, 360.0]);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().session_text(), text);
    // The tab of the folders and the tab of the file, after the tab of c.txt and d.txt.
    let (titles, active) = harness.state().tabs();
    assert_eq!(titles.len(), 3);
    assert_eq!(active, 2);
    assert!(shown_file(&mut harness).ends_with("two.txt"));
    assert!(harness.state_mut().folder_view().is_some());

    // Without tabs to open, the start screen stays.
    let mut app = App::start().with_session("active 0\n", &egui::Context::default());
    assert!(app.start_screen().is_some());
}

#[test]
fn history_panel_of_a_folder() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("lib/one.rs", "1\n").write("other.txt", "o\n");
    let added = repo.commit("Add lib");
    repo.write("lib/one.rs", "one\n").write("lib/two.rs", "2\n");
    repo.commit("Change lib");
    repo.rename("lib/one.rs", "src/one.rs");
    repo.rename("lib/two.rs", "src/two.rs");
    repo.write("src/three.rs", "3\n");
    let renamed = repo.commit("Rename lib to src");
    repo.write("other.txt", "not in the folder\n");
    repo.commit("Change another file");
    let src = real(repo.path()).join("src").display().to_string();

    let mut harness = start_harness(App::start(), [1300.0, 800.0]);
    open_from_start(&mut harness, &format!("{src}@HEAD~1"), &src);
    harness.get_by_label(icon::CLOCK_COUNTER_CLOCKWISE).click();
    harness.step();
    // A folder history from the start, also while its commits load.
    assert!(harness.state_mut().history().unwrap().folder);
    wait_for_history(&mut harness);
    let panel = harness.state_mut().history().unwrap();
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert!(panel.folder);
    // The commits of the folder, followed to its old name, and not the other file.
    assert_eq!(panel.entries().len(), 3);

    // The rename compares the old folder before it with the new folder.
    harness.get_by_label_contains("Rename lib to src").click();
    wait_until_loaded(&mut harness);
    assert!(harness.state().message().is_none());
    let lib = real(repo.path()).join("lib").display().to_string();
    assert!(
        folders_title(&mut harness).starts_with(&format!("{lib}@")),
        "{}",
        folders_title(&mut harness)
    );
    assert!(folders_title(&mut harness).ends_with(&format!("{src}@{}", &renamed[..12])));
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["three.rs"]
    );
    save(&mut harness, "history_folder");
    // A file of the commit opens, and the history of the folder stays.
    for key in [egui::Key::ArrowDown, egui::Key::Enter] {
        harness.key_press(key);
        harness.run();
    }
    assert!(harness.state().shows_file());
    assert!(harness.state_mut().history().unwrap().folder);
    harness.key_press(egui::Key::Escape);
    harness.run();

    // The commit that added the folder is compared with no folder.
    harness.get_by_label_contains("Add lib").click();
    wait_until_loaded(&mut harness);
    assert!(
        harness.state().message().is_none(),
        "{:?}",
        harness.state().message()
    );
    assert!(folders_title(&mut harness).ends_with(&format!("{lib}@{}", &added[..12])));
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["one.rs"]
    );
    // Comparing again keeps the side that does not exist as an empty folder.
    harness.key_press(egui::Key::F5);
    wait_until_loaded(&mut harness);
    assert!(
        harness.state().message().is_none(),
        "{:?}",
        harness.state().message()
    );
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["one.rs"]
    );
}

#[test]
fn a_failed_tab_of_the_session_does_not_open_its_file_later() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.txt", "1\n").write("b/one.txt", "one\n");
    let path = |name: &str| repo.path().join(name).display().to_string();
    // A tab of folders that are gone, with one.txt open.
    let text = format!("active 0\none.txt\t\t{}\t{}", path("gone"), path("b"));
    let app = App::start().with_session(&text, &egui::Context::default());
    let mut harness = start_harness(app, [1100.0, 360.0]);
    wait_until_loaded(&mut harness);
    assert!(harness.state_mut().start_screen().is_some());
    // Other folders with the same file: they open without it.
    let start = harness.state_mut().start_screen().unwrap();
    start.left.clear();
    start.right.clear();
    open_from_start(&mut harness, &path("a"), &path("b"));
    assert!(!harness.state().shows_file());
}

#[test]
fn a_file_of_the_history_is_not_a_pair_of_the_folders() {
    use egui_phosphor::regular as icon;
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [1300.0, 460.0]);
    open_main_rs(&mut harness);
    harness.get_by_label(icon::CLOCK_COUNTER_CLOCKWISE).click();
    wait_for_history(&mut harness);
    harness.get_by_label_contains("first").click();
    wait_until_loaded(&mut harness);
    assert!(harness.state().shows_file());
    assert_eq!(
        harness.state_mut().folder_view().unwrap().opened_pair(),
        None
    );
    // The next file is the first one of the folders, not the one after main.rs.
    harness.key_press_modifiers(egui::Modifiers::ALT, egui::Key::ArrowDown);
    harness.step();
    // The panel reads the history of that file.
    wait_for_history(&mut harness);
    assert!(shown_file(&mut harness).contains("new_name.rs"));
}

/// The two folders of the folder view on the screen.
fn folders_title(harness: &mut Harness<'_, App>) -> String {
    harness
        .state_mut()
        .folder_view()
        .expect("a folder view")
        .title()
}

#[test]
fn the_open_file_stays_the_current_one_when_the_rows_change() {
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [1100.0, 360.0]);
    open_main_rs(&mut harness);
    // Collapsing a folder above it in the panel moves the rows.
    harness.get_by_label("src/parser/").click();
    harness.run();
    assert_eq!(
        tree_items(&mut harness),
        [
            "src/",
            "src/parser/",
            "src/main.rs",
            "CHANGELOG.md",
            "removed.txt"
        ]
    );
    // The next file is still the one after main.rs.
    harness.key_press_modifiers(egui::Modifiers::ALT, egui::Key::ArrowDown);
    harness.run();
    assert!(shown_file(&mut harness).contains("CHANGELOG.md"));
}

#[test]
fn escape_closes_a_menu_and_leaves_the_file_open() {
    let (_repo, app) = folder_app();
    let mut harness = start_harness(app, [1100.0, 360.0]);
    open_main_rs(&mut harness);
    // The menu of the text.
    right_click(&mut harness, egui::pos2(700.0, 200.0));
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().shows_file());
    // The menu of a row of the list of files.
    row_menu(&mut harness, "CHANGELOG.md");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().shows_file());
    // Without a menu, Esc leaves the file open too.
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().shows_file());
}

#[test]
fn no_history_button_outside_git() {
    use egui_phosphor::regular as icon;
    let dir = std::env::temp_dir().join(format!("anydiff-no-git-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in [("a/one.txt", "1\n"), ("b/one.txt", "2\n")] {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let path = |name: &str| dir.join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 360.0]);
    // Folders outside Git: no history to list.
    open_from_start(&mut harness, &path("a"), &path("b"));
    assert!(
        harness
            .query_by_label(icon::CLOCK_COUNTER_CLOCKWISE)
            .is_none()
    );
    // Their file neither.
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(harness.state().shows_file());
    assert!(
        harness
            .query_by_label(icon::CLOCK_COUNTER_CLOCKWISE)
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A path as anydiff shows it: without links on the way, as /var on macOS, and with long names,
/// as on Windows.
fn real(path: impl AsRef<std::path::Path>) -> std::path::PathBuf {
    dunce::canonicalize(path).unwrap()
}

/// Runs frames until the chooser of a Git point has loaded what it lists.
fn wait_for_picker(harness: &mut Harness<'_, App>) {
    // A click starts the loading one frame later.
    harness.step();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        harness.step();
        if !harness.state_mut().point_picker().unwrap().is_loading() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !harness.state_mut().point_picker().unwrap().is_loading(),
        "the chooser did not load"
    );
    harness.run();
}

#[test]
fn git_points_are_chosen_from_lists() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("src/a.txt", "one\n");
    repo.commit("first");
    repo.git(&["tag", "v1"]);
    repo.write("src/a.txt", "two\n");
    let second = repo.commit("second");
    repo.branch("feature");
    repo.write("src/a.txt", "feature\n");
    repo.commit("feature work");
    repo.checkout("main");
    let root = dunce::canonicalize(repo.path()).unwrap();

    let mut harness = start_harness(App::start(), [1100.0, 720.0]);
    harness.state_mut().start_screen().unwrap().left = root.display().to_string();
    harness.run();

    // The left field: the commit "second" of the branch feature, and the file src/a.txt.
    harness
        .get_all_by_label(icon::GIT_BRANCH)
        .next()
        .unwrap()
        .click();
    wait_for_picker(&mut harness);
    save(&mut harness, "picker_branches");
    // HEAD is one of the versions that are always there.
    harness
        .get_all_by_label_contains("main    ")
        .next()
        .unwrap()
        .click();
    harness.run();
    assert_eq!(
        harness.state_mut().point_picker().unwrap().locator(),
        Some(anydiff_core::Locator::at_rev(&root, "HEAD"))
    );
    save(&mut harness, "picker_head");
    harness.get_by_label_contains("feature work").click();
    harness.run();
    // The list of commits starts at the branch chosen last.
    harness.get_by_label("Commits").click();
    wait_for_picker(&mut harness);
    harness.get_by_label_contains("  second  ").click();
    harness.run();
    save(&mut harness, "picker_commits");
    harness.get_by_label_contains("Browse").click();
    wait_for_picker(&mut harness);
    harness.get_by_label_contains("src/a.txt").click();
    harness.run();
    save(&mut harness, "picker_paths");
    harness.get_by_label("Use").click();
    harness.run();
    let a = root.join("src").join("a.txt");
    assert_eq!(
        harness.state_mut().start_screen().unwrap().left,
        format!("{}@{second}", a.display())
    );

    // The right field starts from the left side: the same repository and path, here on disk.
    harness
        .get_all_by_label(icon::GIT_BRANCH)
        .nth(1)
        .unwrap()
        .click();
    wait_for_picker(&mut harness);
    harness.get_by_label_contains("Working tree").click();
    harness.run();
    harness.get_by_label("Use").click();
    harness.run();
    assert_eq!(
        harness.state_mut().start_screen().unwrap().right,
        a.display().to_string()
    );
    harness
        .get_by_label(&format!("{}  Compare", icon::ARROWS_LEFT_RIGHT))
        .click();
    wait_until_loaded(&mut harness);
    assert!(harness.state().shows_file());

    // The Git button of the left header changes the point of that side: the tag v1.
    harness
        .get_all_by_label(icon::GIT_BRANCH)
        .next()
        .unwrap()
        .click();
    wait_for_picker(&mut harness);
    harness.get_by_label("Tags").click();
    harness.run();
    save(&mut harness, "picker_header");
    harness.get_by_label_contains("v1").click();
    harness.run();
    harness.get_by_label("Use").click();
    wait_until_loaded(&mut harness);
    assert_eq!(
        labels(&mut harness),
        format!("{}@v1  vs  {}", a.display(), a.display())
    );
    assert!(harness.state().message().is_none());
}

#[test]
fn what_a_branch_changed_is_chosen_in_the_git_dialog() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "one\n").write("b.txt", "one\n");
    repo.commit("first");
    repo.branch("feature");
    repo.write("a.txt", "two\n");
    repo.commit("feature work");
    repo.checkout("main");
    repo.write("b.txt", "two\n");
    repo.commit("main work");
    let root = real(repo.path()).display().to_string();
    let mut harness = start_harness(App::start(), [1100.0, 760.0]);
    harness.state_mut().start_screen().unwrap().left = root.clone();
    harness.run();
    let open_picker = |harness: &mut Harness<'_, App>| {
        let mut buttons = harness.get_all_by_label(icon::GIT_BRANCH);
        buttons.next().unwrap().click();
        drop(buttons);
        wait_for_picker(harness);
    };
    open_picker(&mut harness);
    harness.get_by_label_contains("feature work").click();
    harness.run();
    harness.get_by_label("Merge base with").click();
    harness.run();
    save(&mut harness, "picker_parted");
    harness.get_by_label("Use").click();
    harness.run();
    let left = format!("{root}@main...feature");
    assert_eq!(harness.state_mut().start_screen().unwrap().left, left);
    // The dialog opens again on the same choice.
    open_picker(&mut harness);
    harness.get_by_label("Use").click();
    harness.run();
    assert_eq!(harness.state_mut().start_screen().unwrap().left, left);

    // The left side alone gives the branch as the right one.
    harness
        .get_by_label(&format!("{}  Compare", icon::ARROWS_LEFT_RIGHT))
        .click();
    harness.step();
    wait_until_loaded(&mut harness);
    assert_eq!(
        harness.state_mut().folder_view().unwrap().visible_paths(),
        ["a.txt"]
    );
    assert_eq!(
        harness.state().recents()[0],
        [left, format!("{root}@feature")]
    );
}

#[test]
fn a_tag_with_an_at_sign_and_a_branch_named_index_can_be_chosen() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit("first");
    repo.git(&["tag", "pkg@1.0.0"]);
    repo.git(&["branch", "index"]);
    let root = dunce::canonicalize(repo.path()).unwrap();
    for (tab, name, rev) in [
        ("Tags", "pkg@1.0.0", "pkg@1.0.0"),
        ("Branches", "index", "refs/heads/index"),
    ] {
        let mut harness = start_harness(App::start(), [1100.0, 720.0]);
        harness.state_mut().start_screen().unwrap().left = root.display().to_string();
        harness.run();
        harness
            .get_all_by_label(icon::GIT_BRANCH)
            .next()
            .unwrap()
            .click();
        wait_for_picker(&mut harness);
        harness.get_by_label(tab).click();
        harness.run();
        harness.get_by_label_contains(&format!("  {name}")).click();
        harness.run();
        harness.get_by_label("Use").click();
        harness.run();
        let text = harness.state_mut().start_screen().unwrap().left.clone();
        let locator = anydiff_core::Locator::parse(&text);
        assert_eq!(locator, anydiff_core::Locator::at_rev(&root, rev), "{text}");
        anydiff_core::Source::open(&locator).unwrap();
    }
}

/// The title of a tab that compares two files with different names.
fn pair_title(left: &str, right: &str) -> String {
    format!(
        "{left}  {}  {right}",
        egui_phosphor::regular::ARROWS_LEFT_RIGHT
    )
}

/// A harness with short frames, so that two clicks one frame apart are a double click.
fn quick_harness(app: App, size: [f32; 2]) -> Harness<'static, App> {
    let mut harness = Harness::builder()
        .with_size(size)
        .with_max_steps(64)
        .with_step_dt(0.05)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), app);
    harness.run();
    harness
}

/// Clicks twice at a point, one frame apart, as a double click.
fn double_click(harness: &mut Harness<'_, App>, pos: egui::Pos2) {
    harness.hover_at(pos);
    harness.run();
    for frame in 0..2 {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        if frame == 0 {
            harness.step();
        }
    }
    harness.run();
}

#[test]
fn files_of_folders_open_in_tabs_of_a_group() {
    use egui::{Key, Modifiers};
    let (_repo, app) = folder_app();
    let mut harness = quick_harness(app, [1100.0, 360.0]);
    open_main_rs(&mut harness);
    let main = "main.rs".to_string();
    let moved = pair_title("old_name.rs", "new_name.rs");
    assert_eq!(
        harness.state().tabs(),
        (vec!["anydiff".to_string(), main], 1)
    );

    // A click in the list of files opens the file in the tab on the screen.
    harness
        .get_by_role_and_label(egui::accesskit::Role::TreeItem, "CHANGELOG.md")
        .click();
    harness.run();
    let changelog = "CHANGELOG.md".to_string();
    assert_eq!(
        harness.state().tabs(),
        (vec!["anydiff".to_string(), changelog.clone()], 1)
    );

    // A double click opens it in a new tab, and the tab keeps its file.
    let row = harness
        .get_by_label("src/parser/new_name.rs")
        .rect()
        .center();
    double_click(&mut harness, row);
    assert_eq!(
        harness.state().tabs(),
        (
            vec!["anydiff".to_string(), changelog.clone(), moved.clone()],
            2
        )
    );
    save(&mut harness, "group_tabs");

    // A file that a tab shows already is shown in its tab.
    harness
        .get_by_role_and_label(egui::accesskit::Role::TreeItem, "CHANGELOG.md")
        .click();
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), 3);
    assert_eq!(harness.state().tabs().1, 1);

    // The first tab of the group shows the folders.
    harness.get_by_label("anydiff").click();
    harness.run();
    assert!(!harness.state().shows_file());
    assert_eq!(harness.state().tabs().1, 0);
    save(&mut harness, "group_folders");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Tab);
    harness.run();
    assert!(shown_file(&mut harness).contains("CHANGELOG.md"));

    // Ctrl+W closes the tab of the file, and the next tab shows.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    harness.run();
    assert_eq!(
        harness.state().tabs(),
        (vec!["anydiff".to_string(), moved.clone()], 1)
    );

    // Closing the folders asks first, as their files close too.
    harness.get_by_label("Close anydiff").click();
    harness.run();
    save(&mut harness, "group_close");
    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), 2);
}

#[test]
fn swapped_folders_open_their_files_again() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/one.txt", "1\n")
        .write("a/two.txt", "2\n")
        .write("b/one.txt", "one\n")
        .write("b/two.txt", "two\n");
    let path = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = quick_harness(App::start(), [1100.0, 360.0]);
    open_from_start(&mut harness, &path("a"), &path("b"));
    for key in [egui::Key::ArrowDown, egui::Key::Enter] {
        harness.key_press(key);
        harness.run();
    }
    harness
        .get_by_role_and_label(egui::accesskit::Role::TreeItem, "two.txt")
        .click();
    harness.run();
    let row = harness
        .get_by_role_and_label(egui::accesskit::Role::TreeItem, "one.txt")
        .rect()
        .center();
    double_click(&mut harness, row);
    let one = "one.txt".to_string();
    let two = "two.txt".to_string();
    assert_eq!(
        harness.state().tabs(),
        (vec![pair_title("a", "b"), two.clone(), one.clone()], 2)
    );
    // Swapping the folders, from their tab, opens the same files in the swapped folders.
    harness.get_by_label(&pair_title("a", "b")).click();
    harness.run();
    assert!(!harness.state().shows_file());
    harness.key_press_modifiers(
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::P,
    );
    harness.run();
    type_text(&mut harness, "swap");
    harness.key_press(egui::Key::Enter);
    wait_until_loaded(&mut harness);
    assert_eq!(
        harness.state().tabs(),
        (vec![pair_title("b", "a"), two, one], 0)
    );
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
    harness.run();
    let separator = std::path::MAIN_SEPARATOR;
    assert!(shown_file(&mut harness).contains(&format!("a{separator}two.txt")));
}

#[test]
fn comparisons_of_other_commands_open_in_new_tabs() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/x.txt", "one\n")
        .write("b/x.txt", "two\n")
        .write("c.txt", "c\n")
        .write("d.txt", "d\n");
    let side = |name: &str| anydiff_core::Locator::disk(repo.path().join(name));
    let mut harness = start_harness(App::start(), [1000.0, 520.0]);
    let ctx = harness.ctx.clone();

    // The empty start screen gives its place to the folders
    let folders = anydiff_app::Open {
        sides: vec![side("a"), side("b")],
        ..anydiff_app::Open::default()
    };
    harness.state_mut().open_tab(folders, &ctx);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().tabs().0.len(), 1);
    assert!(harness.state_mut().folder_view().is_some());

    let files = anydiff_app::Open {
        sides: vec![side("c.txt"), side("d.txt")],
        ..anydiff_app::Open::default()
    };
    harness.state_mut().open_tab(files, &ctx);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().tabs().0.len(), 2);
    assert_eq!(harness.state().tabs().1, 1);
    assert!(harness.state_mut().file_view().is_some());

    harness
        .state_mut()
        .open_tab(anydiff_app::Open::default(), &ctx);
    harness.run();
    assert_eq!(harness.state().tabs().0.len(), 3);
    assert_eq!(harness.state().tabs().1, 2);
    assert!(harness.state_mut().start_screen().is_some());
}

#[test]
fn long_lists_and_many_tabs_fit_the_window() {
    let repo = anydiff_testutil::TestRepo::new();
    for i in 0..60 {
        repo.write(&format!("a/f{i:02}.txt"), "a\n")
            .write(&format!("b/f{i:02}.txt"), "b\n");
    }
    let path = |name: &str| repo.path().join(name).display().to_string();
    let size = [760.0, 420.0];
    let mut harness = start_harness(App::start(), size);
    open_from_start(&mut harness, &path("a"), &path("b"));
    for i in 0..10 {
        harness.state_mut().folder_view().unwrap().open_request = Some((i, true));
        harness.run();
    }
    assert_eq!(harness.state().tabs(), {
        let mut titles = vec![pair_title("a", "b")];
        titles.extend((0..10).map(|i| format!("f{i:02}.txt")));
        (titles, 10)
    });

    // The tabs scroll, so that the tab on the screen is left of the buttons of the bar.
    let plus = harness
        .get_by_label(egui_phosphor::regular::PLUS)
        .rect()
        .left();
    let shown = harness
        .get_by_role_and_label(egui::accesskit::Role::Tab, "f09.txt")
        .rect();
    assert!(shown.right() <= plus, "{shown:?} {plus}");
    save(&mut harness, "many_tabs");

    // At the end of the list of files, the last file is at the bottom of the panel.
    // The wheel turns over the row of the file on the screen, which is in view in full.
    let row = harness
        .get_by_role_and_label(egui::accesskit::Role::TreeItem, "f09.txt")
        .rect()
        .center();
    harness.hover_at(row);
    harness.run();
    for _ in 0..10 {
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -2000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
    }
    let last = harness
        .get_by_role_and_label(egui::accesskit::Role::TreeItem, "f59.txt")
        .rect();
    save(&mut harness, "files_panel_end");
    assert!(
        last.bottom() > size[1] - 2.0 * last.height(),
        "{last:?} {}",
        size[1]
    );
}

#[test]
fn rules_of_the_command_line_stay_with_the_folders() {
    use anydiff_core::{CompareOptions, PathRules};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a/Plugins/Sim/unit.cs", "unit\n")
        .write("a/notes.md", "notes\n")
        .write("a/Main.sln", "left\n")
        .write("b/Sim/unit.cs", "unit\n")
        .write("b/Sim.sln", "right\n");
    let side = |name: &str| anydiff_core::Locator::disk(repo.path().join(name));
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    let ctx = harness.ctx.clone();
    let open = anydiff_app::Open {
        sides: vec![side("a"), side("b")],
        compare: Some(CompareOptions {
            rules: PathRules {
                exclude: vec!["*.md".to_string()],
                maps: vec![("Plugins/Sim".to_string(), "Sim".to_string())],
                pairs: vec![("Main.sln".to_string(), "Sim.sln".to_string())],
                ..PathRules::default()
            },
            ..CompareOptions::default()
        }),
        ..anydiff_app::Open::default()
    };
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(&mut harness);
    let pairs = |harness: &mut Harness<'_, App>| -> Vec<(String, String)> {
        let path =
            |e: &Option<anydiff_core::Entry>| e.as_ref().map_or(String::new(), |e| e.path.clone());
        harness
            .state_mut()
            .folder_view()
            .unwrap()
            .comparison
            .pairs
            .iter()
            .map(|p| (path(&p.left), path(&p.right)))
            .collect()
    };
    let paired = [
        ("Main.sln".to_string(), "Sim.sln".to_string()),
        ("Plugins/Sim/unit.cs".to_string(), "Sim/unit.cs".to_string()),
    ];
    assert_eq!(pairs(&mut harness), paired);
    assert!(harness.query_by_label_contains("3 rules").is_some());
    save(&mut harness, "folder_rules");

    // The rules go with the tab into the next session.
    let text = harness.state().session_text();
    assert!(text.contains("exclude=*.md"), "{text}");

    // Swapped folders keep the rules, with the sides of the maps and pairs swapped.
    harness.key_press_modifiers(
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::P,
    );
    harness.run();
    type_text(&mut harness, "swap");
    harness.key_press(egui::Key::Enter);
    wait_until_loaded(&mut harness);
    let swapped: Vec<(String, String)> =
        paired.iter().map(|(l, r)| (r.clone(), l.clone())).collect();
    assert_eq!(pairs(&mut harness), swapped);
}

#[test]
fn the_panel_of_files_shows_the_file_of_a_tab_at_once() {
    use egui::accesskit::Role;
    let repo = anydiff_testutil::TestRepo::new();
    for i in 0..60 {
        repo.write(&format!("a/f{i:02}.txt"), "a\n")
            .write(&format!("b/f{i:02}.txt"), "b\n");
    }
    let path = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = Harness::builder()
        .with_size([760.0, 420.0])
        .with_max_steps(200)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.show(ui), App::start());
    harness.run();
    open_from_start(&mut harness, &path("a"), &path("b"));
    for i in [0, 50, 59] {
        harness.state_mut().folder_view().unwrap().open_request = Some((i, true));
        harness.run();
    }
    // The first frame after a click on a tab shows its file in the list, where it stays,
    // also the last file, which cannot go to the middle of the list.
    for name in ["f00.txt", "f59.txt", "f00.txt", "f50.txt", "f59.txt"] {
        harness.get_by_role_and_label(Role::Tab, name).click();
        let mut tops = Vec::new();
        for _ in 0..20 {
            harness.step();
            tops.push(
                harness
                    .query_by_role_and_label(Role::TreeItem, name)
                    .map(|node| node.rect().top()),
            );
        }
        harness.run();
        assert!(tops[0].is_some(), "{name}");
        assert!(tops.iter().all(|top| *top == tops[0]), "{name} {tops:?}");
    }

    // A file opened from the tree of the folders is in view in the list at once.
    harness
        .get_by_role_and_label(Role::Tab, &pair_title("a", "b"))
        .click();
    harness.run();
    harness.state_mut().folder_view().unwrap().open_request = Some((30, true));
    harness.step();
    harness.step();
    assert!(
        harness
            .query_by_role_and_label(Role::TreeItem, "f30.txt")
            .is_some()
    );
}

/// Text in many scripts finds its fonts among the fonts of the system, as in the window,
/// where eframe adds the same provider. The harness fails on a character that no font has.
/// Windows and macOS have fonts for all these scripts. A Linux system may not.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn text_in_other_scripts_takes_fonts_of_the_system() {
    let text = "Arabic عائشة بنت حسن\nHebrew דוד בן גוריון\nChinese 王小明\n\
                Japanese 山田 太郎 やまだ\nKorean 김민준\nDevanagari राम प्रसाद\n";
    let app = App::from_loaded(Loaded::Files(
        input("a.txt", text),
        input("b.txt", &text.replace("王小明", "李华")),
    ));
    let mut harness = harness_with_system_fonts(app, [900.0, 300.0]);
    save(&mut harness, "other_scripts");
}

/// A harness whose window takes fonts of the system for missing characters, as eframe sets it.
#[cfg(any(windows, target_os = "macos"))]
fn harness_with_system_fonts(app: App, size: [f32; 2]) -> Harness<'static, App> {
    // The provider comes before the first text is laid out, as eframe adds it.
    let mut provider = Some(std::sync::Arc::new(
        egui_system_font_provider::SystemFontProvider::new(),
    ));
    let mut harness = Harness::builder()
        .with_size(size)
        .with_max_steps(64)
        .wgpu()
        .build_ui_state(
            move |ui, app: &mut App| {
                if let Some(provider) = provider.take() {
                    ui.ctx().add_font_provider(provider);
                }
                app.show(ui);
            },
            app,
        );
    harness.run();
    harness
}

/// Wide characters take two columns, so that a wrapped row of them fits in the pane.
/// The rows are tested in `text`. This draws them with the fonts of the system.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn chinese_and_japanese_lines_wrap_inside_the_pane() {
    use anydiff_app::Display;
    let cjk = "漢字と仮名の長い行".repeat(12);
    let left = format!("ascii {}\n{cjk}\nend\n", "x".repeat(150));
    let right = format!("ascii {}\n{cjk}。\nend\n", "x".repeat(150));
    let app = App::from_loaded(Loaded::Files(input("a.txt", &left), input("b.txt", &right)));
    let mut harness = harness_with_system_fonts(app, [1000.0, 300.0]);
    harness
        .state_mut()
        .file_view()
        .unwrap()
        .set_display(Display {
            wrap: true,
            ..Display::default()
        });
    harness.run();
    save(&mut harness, "wrap_cjk");
}

/// A window with a merge of three texts. The result is saved to the file `out`.
fn open_merge(repo: &anydiff_testutil::TestRepo, texts: [&str; 3]) -> Harness<'static, App> {
    let names = ["left", "base", "right"];
    for (name, text) in names.iter().zip(texts) {
        repo.write(name, text);
    }
    let mut harness = start_harness(App::start(), [1300.0, 460.0]);
    let open = anydiff_app::Open {
        sides: names
            .iter()
            .map(|name| anydiff_core::Locator::disk(repo.path().join(name)))
            .collect(),
        output: Some(repo.path().join("out")),
        ..Default::default()
    };
    let ctx = harness.ctx.clone();
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(&mut harness);
    harness
}

/// Presses a key with modifiers and draws the frames after it.
fn press(harness: &mut Harness<'_, App>, modifiers: egui::Modifiers, key: egui::Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run();
}

/// Takes the changes of a merge that are no conflicts, saves, and reads the result.
fn take_all_and_save(harness: &mut Harness<'_, App>, repo: &anydiff_testutil::TestRepo) -> String {
    harness
        .get_by_label_contains("Apply non-conflicting")
        .click();
    harness.run();
    press(harness, egui::Modifiers::COMMAND, egui::Key::S);
    repo.read("out")
}

#[test]
fn matches_are_counted_and_replaced() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "cat\r\nx\r\n")
        .write("b", "cat Cat\r\nx\r\nconcat cat\r\n");
    let file = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &file("a"), &file("b"));
    click_text(&mut harness, 700.0, 0);
    let text = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.text(Side::Right).to_string()
    };
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "cat");
    assert!(harness.query_by_label("4 results").is_some());
    harness.get_by_label("Match whole word").click();
    harness.run();
    assert!(harness.query_by_label("3 results").is_some());
    harness.get_by_label("Match case").click();
    harness.run();
    assert!(harness.query_by_label("2 results").is_some());
    // The cursor is after the first match.
    for place in ["2 of 2", "1 of 2"] {
        harness.get_by_label("Next").click();
        harness.run();
        assert!(harness.query_by_label(place).is_some());
    }

    // The replacement has the focus with a query there, and Enter replaces one match.
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "dog");
    save(&mut harness, "replace");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(text(&mut harness), "dog Cat\r\nx\r\nconcat cat\r\n");
    assert!(harness.query_by_label("1 of 1").is_some());

    // All matches of a regular expression at once, and undo in one step
    harness.get_by_label("Match whole word").click();
    harness.run();
    harness.get_by_label("Use regular expression").click();
    harness.run();
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.selected_text(Side::Right), "cat");
    press(&mut harness, Modifiers::COMMAND, Key::F);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    type_text(&mut harness, "(c)(.)t");
    press(&mut harness, Modifiers::COMMAND, Key::H);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    type_text(&mut harness, "$2$1\\n");
    harness.get_by_label("Replace all").click();
    harness.run();
    assert_eq!(text(&mut harness), "dog Cat\r\nx\r\nconac\r\n ac\r\n\r\n");
    assert!(harness.query_by_label("2 matches replaced").is_some());
    assert!(harness.query_by_label("No results").is_some());
    let ctx = harness.ctx.clone();
    let view = harness.state_mut().file_view().unwrap();
    view.run(anydiff_app::commands::Command::Undo, &ctx);
    assert_eq!(text(&mut harness), "dog Cat\r\nx\r\nconcat cat\r\n");

    // A wrong expression says so.
    press(&mut harness, Modifiers::COMMAND, Key::F);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    type_text(&mut harness, "(");
    assert!(
        harness
            .query_by_label("Invalid regular expression")
            .is_some()
    );
}

#[test]
fn a_replacement_in_a_merge_is_undone_in_one_step() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    let mut harness = open_merge(&repo, ["L\nx\na\n", "a\nx\na\n", "a\nx\na\n"]);
    let state = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        (view.unresolved(), view.result_text().to_string())
    };
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "a");
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "b");
    harness.get_by_label("Replace all").click();
    harness.run();
    // The change that has a match still waits for a choice.
    assert_eq!(state(&mut harness), (1, "b\nx\nb\n".to_string()));
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(state(&mut harness), (1, "a\nx\na\n".to_string()));
}

#[test]
fn replace_goes_on_after_the_new_text_in_the_unified_view() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "foo 1\nfoo 2\n")
        .write("b", "foo 1\nfoo 2\nfoo 3\n");
    let file = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &file("a"), &file("b"));
    click_text(&mut harness, 700.0, 0);
    harness
        .state_mut()
        .set_view_mode(anydiff_app::ViewMode::Unified);
    harness.run();
    let text = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.text(Side::Right).to_string()
    };
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "foo");
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "xfoo");
    // The first Enter only selects.
    for _ in 0..3 {
        press(&mut harness, Modifiers::NONE, Key::Enter);
    }
    assert_eq!(text(&mut harness), "xfoo 1\nxfoo 2\nfoo 3\n");
    // The field has the keys of the text while the user types in it.
    press(&mut harness, take_modifiers(), Key::ArrowLeft);
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.text(Side::Left), "foo 1\nfoo 2\n");
    // Without the bar, undo works in this view too.
    press(&mut harness, Modifiers::NONE, Key::Escape);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(text(&mut harness), "xfoo 1\nfoo 2\nfoo 3\n");
    press(&mut harness, Modifiers::COMMAND, Key::Y);
    assert_eq!(text(&mut harness), "xfoo 1\nxfoo 2\nfoo 3\n");
    // A dialog has the keys.
    press(&mut harness, Modifiers::COMMAND, Key::Comma);
    press(&mut harness, Modifiers::COMMAND, Key::H);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.query_by_label("Match case").is_none());
}

#[test]
fn the_keys_of_a_bar_do_not_edit_the_text() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    let old = "one\nfoo\nfoo\n";
    repo.write("a", "x\n").write("b", old);
    repo.commit("first");
    let file = |name: &str| repo.path().join(name).display().to_string();
    let open = |left: &str| {
        let mut harness = start_harness(App::start(), [1000.0, 420.0]);
        open_from_start(&mut harness, left, &file("b"));
        click_text(&mut harness, 700.0, 0);
        harness
    };
    let text = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        view.text(Side::Right).to_string()
    };
    for key in [Key::Enter, Key::Space] {
        // The button has the focus, as after Tab.
        let mut harness = open(&file("a"));
        press(&mut harness, Modifiers::COMMAND, Key::H);
        type_text(&mut harness, "foo");
        press(&mut harness, Modifiers::COMMAND, Key::H);
        type_text(&mut harness, "bar");
        harness.get_by_label("Replace all").focus();
        harness.run();
        press(&mut harness, Modifiers::NONE, key);
        assert_eq!(text(&mut harness), "one\nbar\nbar\n");
        press(&mut harness, Modifiers::COMMAND, Key::Z);
        assert_eq!(text(&mut harness), old);
        // The first one is that of the window.
        harness.get_all_by_label("Close").last().unwrap().focus();
        harness.run();
        press(&mut harness, Modifiers::NONE, key);
        assert!(harness.query_by_label("Match case").is_none());
        assert_eq!(text(&mut harness), old);
    }
    let mut harness = open(&file("a"));
    // Cmd+G finds the next match on a Mac.
    let go_to = if cfg!(target_os = "macos") {
        Key::L
    } else {
        Key::G
    };
    press(&mut harness, Modifiers::COMMAND, go_to);
    type_text(&mut harness, "2");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(text(&mut harness), old);
    // The text has the focus after the bar closes.
    type_text(&mut harness, "Q");
    assert_eq!(text(&mut harness), "one\nQfoo\nfoo\n");

    // Undo without the cursor goes back through the edits of both sides, and redo forward.
    let mut harness = open(&file("a"));
    press(&mut harness, Modifiers::NONE, Key::F7);
    press(&mut harness, take_modifiers(), Key::ArrowRight);
    click_text(&mut harness, 200.0, 0);
    type_text(&mut harness, "Q");
    let sides = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        [Side::Left, Side::Right].map(|side| view.text(side).to_string())
    };
    let run = |harness: &mut Harness<'_, App>, command| {
        let ctx = harness.ctx.clone();
        harness.state_mut().file_view().unwrap().run(command, &ctx);
        harness.run();
    };
    use anydiff_app::commands::Command::{Redo, Undo};
    let edited = sides(&mut harness);
    assert!(edited[0].contains('Q') && edited[1] == "x\n", "{edited:?}");
    run(&mut harness, Undo);
    assert_eq!(sides(&mut harness), ["x\n", "x\n"]);
    run(&mut harness, Undo);
    assert_eq!(sides(&mut harness), ["x\n", old]);
    run(&mut harness, Redo);
    assert_eq!(sides(&mut harness), ["x\n", "x\n"]);
    run(&mut harness, Redo);
    assert_eq!(sides(&mut harness), edited);

    // The next match is on the removed line of the left side. Undo is for the side that changed.
    let mut harness = open(&format!("{}@HEAD", file("b")));
    harness
        .state_mut()
        .set_view_mode(anydiff_app::ViewMode::Unified);
    harness.run();
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "one");
    press(&mut harness, Modifiers::COMMAND, Key::H);
    type_text(&mut harness, "two");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(text(&mut harness), "two\nfoo\nfoo\n");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(text(&mut harness), old);
}

/// The modifiers of the keys that take a change.
fn take_modifiers() -> egui::Modifiers {
    if cfg!(target_os = "macos") {
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND
    } else {
        egui::Modifiers::ALT
    }
}

#[test]
fn changes_are_taken_with_the_keys() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "1\nx\n2\ny\n3\nz\n")
        .write("b", "one\nx\ntwo\ny\nthree\nz\n");
    let file = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &file("a"), &file("b"));
    let take = take_modifiers();
    let text = |harness: &mut Harness<'_, App>, side| {
        let view = harness.state_mut().file_view().unwrap();
        view.text(side).to_string()
    };
    // Without a change chosen nothing happens.
    press(&mut harness, take, Key::ArrowRight);
    assert_eq!(
        text(&mut harness, Side::Right),
        "one\nx\ntwo\ny\nthree\nz\n"
    );
    press(&mut harness, Modifiers::NONE, Key::F7);
    press(&mut harness, take, Key::ArrowRight);
    assert_eq!(text(&mut harness, Side::Right), "1\nx\ntwo\ny\nthree\nz\n");
    // The next change is the current one, and the other key copies to the other side.
    press(&mut harness, take, Key::ArrowLeft);
    assert_eq!(text(&mut harness, Side::Left), "1\nx\ntwo\ny\n3\nz\n");
    press(&mut harness, take | Modifiers::SHIFT, Key::ArrowRight);
    assert_eq!(
        text(&mut harness, Side::Right),
        "1\nx\ntwo\ny\nthree\n3\nz\n"
    );
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    press(&mut harness, take, Key::ArrowRight);
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(view.change_count(), 0);
}

#[test]
fn a_merge_is_decided_with_the_keys() {
    use egui::{Key, Modifiers};
    let take = take_modifiers();
    let repo = anydiff_testutil::TestRepo::new();
    // A change of the left side, a conflict, one of the right side and one to leave out
    let mut harness = open_merge(
        &repo,
        [
            "L1\na\nL2\nb\n3\nc\nL4\nd\n",
            "1\na\n2\nb\n3\nc\n4\nd\n",
            "1\na\nR2\nb\nR3\nc\n4\nd\n",
        ],
    );
    let state = |harness: &mut Harness<'_, App>| {
        let view = harness.state_mut().file_view().unwrap();
        (view.unresolved(), view.result_text().to_string())
    };
    press(&mut harness, Modifiers::NONE, Key::F7);
    // The right side did not change there.
    press(&mut harness, take, Key::ArrowLeft);
    assert_eq!(state(&mut harness).0, 4);
    press(&mut harness, take, Key::ArrowRight);
    assert_eq!(state(&mut harness).0, 3);
    // The conflict takes the right lines, then the left ones after them.
    press(&mut harness, take, Key::ArrowLeft);
    assert_eq!(state(&mut harness).0, 3);
    press(&mut harness, take, Key::ArrowRight);
    assert_eq!(state(&mut harness).0, 2);
    press(&mut harness, take, Key::ArrowLeft);
    press(&mut harness, take, Key::Delete);
    assert_eq!(
        state(&mut harness),
        (0, "L1\na\nR2\nL2\nb\nR3\nc\n4\nd\n".to_string())
    );
    // Undo brings the change back that was left out.
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(state(&mut harness).0, 1);
}

#[test]
fn a_recent_merge_is_saved_to_its_output() {
    let repo = anydiff_testutil::TestRepo::new();
    let mut harness = open_merge(&repo, ["1\nx\n", "0\nx\n", "0\nx\n2\n"]);
    repo.write("out", "saved\n");
    let path = |name: &str| repo.path().join(name).display().to_string();
    let recents = harness.state().recents();
    assert_eq!(
        recents,
        [[path("left"), path("base"), path("right"), path("out")]]
    );
    // Opened from the list, the merge is saved to its output.
    harness.get_by_label(egui_phosphor::regular::PLUS).click();
    harness.run();
    save(&mut harness, "recent_merge");
    let row = format!(
        "{}  +  {}  from  {}  into  {}",
        path("left"),
        path("right"),
        path("base"),
        path("out")
    );
    harness.get_by_label(&row).click();
    harness.step();
    wait_until_loaded(&mut harness);
    // The file has the result of the last time, with an edit.
    repo.write("out", "edited\n");
    assert_eq!(take_all_and_save(&mut harness, &repo), "edited\n");
    save(&mut harness, "replace_result");
    harness.get_by_label("Replace the file").click();
    harness.run();
    // The file also changed after the merge was opened.
    harness.get_by_label("Overwrite the disk version").click();
    harness.run();
    assert_eq!(repo.read("out"), "1\nx\n2\n");
    assert_eq!(repo.read("base"), "0\nx\n");
    assert_eq!(harness.state().recents().len(), 1);
}

#[test]
fn a_recent_merge_without_an_output_fills_the_fields() {
    let repo = anydiff_testutil::TestRepo::new();
    for name in ["left", "base", "right"] {
        repo.write(name, name);
    }
    let path = |name: &str| repo.path().join(name).display().to_string();
    let old = [path("left"), path("base"), path("right")];
    let mut recents = anydiff_app::Recents::default();
    recents.list.push(old.to_vec());
    let mut harness = start_harness(App::start().with_recents(recents), [1400.0, 520.0]);
    let row = format!("{}  +  {}  from  {}", old[0], old[2], old[1]);
    harness.get_by_label(&row).click();
    harness.run();
    assert!(!harness.state().is_loading());
    assert_eq!(harness.state_mut().start_screen().unwrap().sides(), old);
    let merge = format!("{}  Merge", egui_phosphor::regular::ARROWS_LEFT_RIGHT);
    harness.get_by_label(&merge).click();
    harness.step();
    wait_until_loaded(&mut harness);
    // The entry has its output now, in the place of the old one.
    let [left, base, right] = old;
    assert_eq!(
        harness.state().recents(),
        [[left, base.clone(), right, base]]
    );
    // It is restored with the tabs of the next session, as any merge into its base.
    assert!(harness.state().session_text().lines().count() > 1);
}

#[test]
fn a_merge_with_an_empty_result_opens() {
    use egui::{Key, Modifiers};
    // Both sides added the file: Git gives an empty base.
    let repo = anydiff_testutil::TestRepo::new();
    let harness = open_merge(&repo, ["1\n", "", "2\n"]);
    assert_eq!(harness.state().message(), None);

    // The whole result is deleted, then a change is taken.
    let repo = anydiff_testutil::TestRepo::new();
    let mut harness = open_merge(&repo, ["", "a\n", "a\n"]);
    click_text(&mut harness, 700.0, 0);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    press(&mut harness, Modifiers::NONE, Key::Delete);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(take_all_and_save(&mut harness, &repo), "");
}

#[test]
fn pasted_lines_get_the_line_breaks_of_the_file() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "a\r\nb\r\n").write("b", "a\r\nb\r\n");
    let file = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &file("a"), &file("b"));
    click_text(&mut harness, 700.0, 0);
    press(&mut harness, Modifiers::NONE, Key::Home);
    harness.event(egui::Event::Paste("one\ntwo\n".to_string()));
    harness.run();
    press(&mut harness, Modifiers::COMMAND, Key::S);
    assert_eq!(repo.read("b"), "one\r\ntwo\r\na\r\nb\r\n");
}

#[test]
fn end_tab_and_the_last_empty_line() {
    use egui::{Key, Modifiers};
    let repo = anydiff_testutil::TestRepo::new();
    let text = "if a:\n    one\n    two\n";
    repo.write("a.txt", text).write("b.txt", text);
    let file = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [900.0, 400.0]);
    open_from_start(&mut harness, &file("a.txt"), &file("b.txt"));
    let cursor = |harness: &mut Harness<'_, App>| harness.state_mut().file_view().unwrap().cursor();
    let press = |harness: &mut Harness<'_, App>, modifiers: Modifiers, key: Key| {
        harness.key_press_modifiers(modifiers, key);
        harness.run();
    };

    // A click at the start of the second line of the right side, then End
    click_text(&mut harness, 520.0, 1);
    press(&mut harness, Modifiers::NONE, Key::Home);
    assert_eq!(cursor(&mut harness).0, 1);
    press(&mut harness, Modifiers::NONE, Key::End);
    assert_eq!(cursor(&mut harness), (1, 7));

    // Tab indents the selected lines, and Shift+Tab takes the indentation back.
    press(&mut harness, Modifiers::SHIFT, Key::ArrowDown);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    press(&mut harness, Modifiers::COMMAND, Key::S);
    assert_eq!(repo.read("b.txt"), "if a:\n        one\n        two\n");
    press(&mut harness, Modifiers::SHIFT, Key::Tab);

    // The cursor after the last line break is on a line of its own.
    press(&mut harness, Modifiers::COMMAND, Key::End);
    press(&mut harness, Modifiers::NONE, Key::End);
    harness.get_by_label("Ln 4, Col 1");
    save(&mut harness, "last_empty_line");
    press(&mut harness, Modifiers::NONE, Key::Tab);
    type_text(&mut harness, "`");
    press(&mut harness, Modifiers::COMMAND, Key::S);
    assert_eq!(repo.read("b.txt"), format!("{text}    `"));
}

#[test]
fn a_dragged_scroll_bar_scrolls_also_away_from_it() {
    let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
    let app = App::from_loaded(Loaded::Files(
        input("a.txt", &text),
        input("b.txt", &text.replace("line 150\n", "changed\n")),
    ));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    let button = |harness: &mut Harness<'_, App>, pos: egui::Pos2, pressed: bool| {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
    };
    let move_to = |harness: &mut Harness<'_, App>, pos: egui::Pos2| {
        harness.event(egui::Event::PointerMoved(pos));
        harness.run();
    };
    let top =
        |harness: &mut Harness<'_, App>| harness.state_mut().file_view().unwrap().top_lines()[1];

    // A press on the bar at the right scrolls nothing before the release.
    let below = egui::pos2(983.0, 300.0);
    move_to(&mut harness, below);
    button(&mut harness, below, true);
    assert_eq!(top(&mut harness), 0.0);
    button(&mut harness, below, false);
    let clicked = top(&mut harness);
    assert!(clicked > 200.0, "{clicked}");
    // A click on the box of the visible part leaves it there.
    button(&mut harness, below, true);
    button(&mut harness, below, false);
    assert_eq!(top(&mut harness), clicked);
    // A drag of the box moves it as far as the pointer, from where it was.
    button(&mut harness, below, true);
    move_to(&mut harness, egui::pos2(983.0, 290.0));
    let moved = clicked - top(&mut harness);
    assert!((5.0..20.0).contains(&moved), "{moved}");
    move_to(&mut harness, egui::pos2(983.0, 0.0));
    assert_eq!(top(&mut harness), 0.0);
    button(&mut harness, egui::pos2(983.0, 0.0), false);

    // A press near the top of the bar, then the pointer goes down over the text.
    let bar = egui::pos2(983.0, 120.0);
    move_to(&mut harness, bar);
    button(&mut harness, bar, true);
    move_to(&mut harness, egui::pos2(900.0, 200.0));
    move_to(&mut harness, egui::pos2(700.0, 300.0));
    let dragged = top(&mut harness);
    assert!(dragged > 150.0, "{dragged}");
    // The text under the pointer was not selected.
    assert_eq!(harness.state_mut().file_view().unwrap().cursor(), (0, 0));
    save(&mut harness, "scroll_bar_dragged");

    // After the release the pointer moves without scrolling.
    button(&mut harness, egui::pos2(700.0, 300.0), false);
    move_to(&mut harness, egui::pos2(700.0, 130.0));
    assert_eq!(top(&mut harness), dragged);

    // The bar under a pane scrolls the long lines also when the pointer leaves it upwards.
    let long = format!("{}\n", "x".repeat(600));
    let app = App::from_loaded(Loaded::Files(input("a.txt", &long), input("b.txt", &long)));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    save(&mut harness, "scroll_bar_horizontal");
    let scroll = |harness: &mut Harness<'_, App>| {
        harness.state_mut().file_view().unwrap().horizontal_scroll()
    };
    let far = egui::pos2(300.0, 351.0);
    move_to(&mut harness, far);
    button(&mut harness, far, true);
    assert_eq!(scroll(&mut harness), 0.0);
    button(&mut harness, far, false);
    assert!(scroll(&mut harness) > 1000.0);
    button(&mut harness, far, true);
    move_to(&mut harness, egui::pos2(0.0, 351.0));
    button(&mut harness, egui::pos2(0.0, 351.0), false);
    assert_eq!(scroll(&mut harness), 0.0);
    let bar = egui::pos2(40.0, 351.0);
    move_to(&mut harness, bar);
    button(&mut harness, bar, true);
    move_to(&mut harness, egui::pos2(300.0, 250.0));
    move_to(&mut harness, egui::pos2(600.0, 200.0));
    let scrolled = harness.state_mut().file_view().unwrap().horizontal_scroll();
    assert!(scrolled > 1000.0, "{scrolled}");
    assert_eq!(harness.state_mut().file_view().unwrap().cursor(), (0, 0));
    button(&mut harness, egui::pos2(600.0, 200.0), false);

    // The unified view has the same bar at the right, with a mark for each change.
    let app = App::from_loaded(Loaded::Files(
        input("a.txt", &text),
        input("b.txt", &text.replace("line 150\n", "changed\n")),
    ));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    let view = harness.state_mut().file_view().unwrap();
    view.mode = anydiff_app::ViewMode::Unified;
    view.set_collapse(SHOW_ALL);
    harness.run();
    save(&mut harness, "scroll_bar_unified");
    button(&mut harness, below, true);
    assert_eq!(harness.state_mut().file_view().unwrap().unified_top(), 0.0);
    button(&mut harness, below, false);
    assert!(harness.state_mut().file_view().unwrap().unified_top() > 200.0);
    let top_of_bar = egui::pos2(983.0, 84.0);
    button(&mut harness, top_of_bar, true);
    button(&mut harness, top_of_bar, false);
    assert_eq!(harness.state_mut().file_view().unwrap().unified_top(), 0.0);
    let bar = egui::pos2(983.0, 100.0);
    move_to(&mut harness, bar);
    button(&mut harness, bar, true);
    move_to(&mut harness, egui::pos2(900.0, 200.0));
    move_to(&mut harness, egui::pos2(500.0, 300.0));
    let unified = harness.state_mut().file_view().unwrap().unified_top();
    assert!(unified > 150.0, "{unified}");
    button(&mut harness, egui::pos2(500.0, 300.0), false);
    move_to(&mut harness, egui::pos2(500.0, 120.0));
    assert_eq!(
        harness.state_mut().file_view().unwrap().unified_top(),
        unified
    );
}

#[test]
fn the_wheel_scrolls_by_whole_lines() {
    let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
    let app = App::from_loaded(Loaded::Files(
        input("a.txt", &text),
        input("b.txt", &text.replace("line 150\n", "changed\n")),
    ));
    let mut harness = start_harness(app, [1000.0, 400.0]);
    let wheel = |harness: &mut Harness<'_, App>, unit: egui::MouseWheelUnit, y: f32| {
        harness.event(egui::Event::PointerMoved(egui::pos2(700.0, 200.0)));
        harness.event(egui::Event::MouseWheel {
            unit,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
    };
    let top =
        |harness: &mut Harness<'_, App>| harness.state_mut().file_view().unwrap().top_lines()[1];
    use egui::MouseWheelUnit::{Line, Point};

    // A notch is three lines, at once.
    wheel(&mut harness, Line, -1.0);
    assert_eq!(top(&mut harness), 3.0);
    // Half notches add up.
    wheel(&mut harness, Line, -0.5);
    assert_eq!(top(&mut harness), 4.0);
    wheel(&mut harness, Line, -0.5);
    assert_eq!(top(&mut harness), 6.0);
    // The points of a touchpad move by a line once they make one.
    wheel(&mut harness, Point, -5.0);
    assert_eq!(top(&mut harness), 6.0);
    wheel(&mut harness, Point, -15.0);
    assert_eq!(top(&mut harness), 7.0);
    // Up again
    wheel(&mut harness, Line, 2.0);
    assert_eq!(top(&mut harness), 1.0);

    // The unified view moves by whole rows too.
    harness.state_mut().file_view().unwrap().mode = anydiff_app::ViewMode::Unified;
    harness
        .state_mut()
        .file_view()
        .unwrap()
        .set_collapse(SHOW_ALL);
    harness.run();
    let before = harness.state_mut().file_view().unwrap().unified_top();
    wheel(&mut harness, Line, -1.0);
    let after = harness.state_mut().file_view().unwrap().unified_top();
    assert_eq!(after, before.round() + 3.0);
}

#[test]
fn the_null_device_opens_as_an_empty_file() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("added.txt", "one\ntwo\n");
    let null = if cfg!(windows) { "nul" } else { "/dev/null" };
    let mut harness = start_harness(App::start(), [900.0, 300.0]);
    let open = anydiff_app::Open {
        sides: vec![
            anydiff_core::Locator::disk(null),
            anydiff_core::Locator::disk(repo.path().join("added.txt")),
        ],
        ..Default::default()
    };
    let ctx = harness.ctx.clone();
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(&mut harness);
    assert_eq!(harness.state().message(), None);
    assert!(harness.state().shows_file());
    save(&mut harness, "null_device");
}

#[test]
fn the_name_the_version_and_the_licenses_are_shown() {
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    let mut harness = start_harness(App::start(), [900.0, 640.0]);
    // The start screen has the name and a line with the version and a link.
    harness.get_by_label("anydiff");
    harness.get_by_label(&format!("anydiff {}", env!("CARGO_PKG_VERSION")));
    assert!(
        harness
            .query_by_label("github.com/acontenti/anydiff")
            .is_none()
    );
    save(&mut harness, "start_with_name");

    // Its link opens the About window.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Link, "About anydiff")
        .click();
    harness.run();
    harness.get_by_label(&version);
    harness.get_by_label("Copyright (c) 2026 Alessandro Contenti");
    harness.get_by_label("github.com/acontenti/anydiff");
    save(&mut harness, "about");

    // The licenses: that of anydiff, then those of the crates.
    harness.get_by_label("Licenses").click();
    harness.run();
    harness.get_by_label("MIT License");
    save(&mut harness, "about_licenses");
    // Esc goes back, then closes the window.
    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.get_by_label(&version);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.query_by_label(&version).is_none());

    // The logo of the title bar opens it too. macOS has the menu of the application for it.
    if cfg!(not(target_os = "macos")) {
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "About anydiff")
            .click();
        harness.run();
        harness.get_by_label(&version);
        harness.key_press(egui::Key::Escape);
        harness.run();
    }

    // The sheet of keys has the same line, and its link opens the About window.
    harness.key_press(egui::Key::F1);
    harness.run();
    // The sheet takes a few frames to reach its size.
    for _ in 0..5 {
        harness.step();
    }
    save(&mut harness, "shortcuts_with_name");
    // The link of the sheet comes after that of the start screen under it.
    let about = egui_kittest::kittest::By::new()
        .role(egui::accesskit::Role::Link)
        .label("About anydiff");
    harness.query_all(about).last().expect("the link").click();
    harness.run();
    harness.get_by_label(&version);
    assert!(harness.query_by_label("Keyboard shortcuts").is_none());
}

const CONFIG_BEFORE: &str = r#"use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Settings read from a `key = value` file.
pub struct Config {
    values: HashMap<String, String>,
}

impl Config {
    pub fn load(path: &Path) -> std::io::Result<Config> {
        let text = fs::read_to_string(path)?;
        let mut values = HashMap::new();
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            if let Some((name, value)) = line.split_once('=') {
                values.insert(name.trim().to_string(), value.trim().to_string());
            }
        }
        Ok(Config { values })
    }

    pub fn get(&self, name: &str) -> Option<&String> {
        self.values.get(name)
    }

    pub fn port(&self) -> u16 {
        self.get("port").and_then(|p| p.parse().ok()).unwrap_or(8080)
    }
}
"#;

const CONFIG_AFTER: &str = r#"use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Settings read from a `name = value` file.
/// Lines that start with `#` are comments.
pub struct Config {
    values: BTreeMap<String, String>,
}

impl Config {
    pub fn load(path: &Path) -> std::io::Result<Config> {
        let text = fs::read_to_string(path)?;
        Ok(Config::parse(&text))
    }

    pub fn parse(text: &str) -> Config {
        let mut values = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((name, value)) = line.split_once('=') {
                values.insert(name.trim().to_string(), value.trim().to_string());
            }
        }
        Config { values }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn port(&self) -> u16 {
        self.get("port").and_then(|p| p.parse().ok()).unwrap_or(8080)
    }
}
"#;

/// Writes the images of the README to `docs/images`.
/// Run it with `cargo test -p anydiff-app --test render -- --ignored readme_images`.
#[test]
#[ignore = "writes the images of the README"]
fn readme_images() {
    use anydiff_core::Locator;
    let repo = anydiff_testutil::TestRepo::new();
    let lines = |name: &str, count: usize| {
        (1..=count)
            .map(|i| format!("// {name} {i}\n"))
            .collect::<String>()
    };
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"settings\"\nversion = \"0.1.0\"\n",
    )
    .write("README.md", "# settings\n\nReads settings files.\n")
    .write(
        "src/main.rs",
        "fn main() {\n    println!(\"settings\");\n}\n",
    )
    .write("src/config.rs", CONFIG_BEFORE)
    .write("src/lexer.rs", &lines("lexer", 40))
    .write("src/legacy.rs", "pub fn old() {}\n")
    .write("src/error.rs", &lines("error", 10))
    .write("docs/format.md", "# Format\n");
    repo.commit("first");
    repo.git(&["tag", "v0.1.0"]);
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"settings\"\nversion = \"0.2.0\"\n",
    )
    .write(
        "src/main.rs",
        "fn main() {\n    println!(\"settings 0.2\");\n}\n",
    )
    .write("src/config.rs", CONFIG_AFTER)
    .rename("src/lexer.rs", "src/parser/lexer.rs")
    .write(
        "src/parser/lexer.rs",
        &lines("lexer", 40).replace("lexer 7\n", "token 7\n"),
    )
    .remove("src/legacy.rs")
    .write("tests/config.rs", "#[test]\nfn parse() {}\n");
    repo.commit("second");

    let images = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images");
    std::fs::create_dir_all(&images).unwrap();
    // A relative path keeps the temporary folder out of the headers.
    std::env::set_current_dir(repo.path().parent().unwrap()).unwrap();
    for (theme, name) in [
        (egui::ThemePreference::Dark, "window-dark.png"),
        (egui::ThemePreference::Light, "window-light.png"),
    ] {
        let mut harness = Harness::builder()
            .with_size([1200.0, 680.0])
            .with_pixels_per_point(1.5)
            .with_max_steps(64)
            .wgpu()
            .build_ui_state(|ui, app: &mut App| app.show(ui), App::start());
        harness.ctx.set_theme(theme);
        let open = anydiff_app::Open {
            sides: vec![
                Locator::at_rev("repo", "v0.1.0"),
                Locator::at_rev("repo", "main"),
            ],
            ..Default::default()
        };
        let ctx = harness.ctx.clone();
        harness.state_mut().open_tab(open, &ctx);
        wait_until_loaded(&mut harness);
        assert_eq!(harness.state().tabs().0.len(), 1);
        for path in ["src/main.rs", "src/config.rs"] {
            if harness.state().shows_file() {
                harness.key_press_modifiers(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::Tab,
                );
                harness.run();
            }
            let view = harness.state_mut().folder_view().unwrap();
            let index = view.pair_with_path(path).unwrap();
            view.select_pair(index, true);
            harness.run();
            harness.key_press(egui::Key::Enter);
            harness.run();
        }
        for _ in 0..20 {
            harness.step();
            std::thread::sleep(Duration::from_millis(20));
        }
        harness.run();
        assert!(shown_file(&mut harness).ends_with("config.rs@main"));
        let image = harness.render().expect("render the window");
        image.save(images.join(name)).expect("save the image");
    }
    // The temporary folder can be deleted only when it is not the current folder.
    std::env::set_current_dir(env!("CARGO_MANIFEST_DIR")).unwrap();
}

#[test]
fn a_tab_that_arrives_while_the_window_closes_asks_about_every_tab_again() {
    let repo = anydiff_testutil::TestRepo::new();
    for name in ["a1", "b1", "a2", "b2", "a3", "b3"] {
        repo.write(name, "one\n");
    }
    let mut harness = start_harness(App::start(), [1000.0, 400.0]);
    open_and_edit(&mut harness, repo.path().join("a1"), repo.path().join("b1"));
    open_and_edit(&mut harness, repo.path().join("a2"), repo.path().join("b2"));
    close_window(&mut harness);
    harness.get_by_label("Save").click();
    harness.run();
    // Another anydiff command opens a tab while the second question is open.
    close_window(&mut harness);
    harness.get_by_label("Discard");
    let ctx = harness.ctx.clone();
    let open = anydiff_app::Open {
        sides: ["a3", "b3"]
            .map(|name| anydiff_core::Locator::disk(repo.path().join(name)))
            .to_vec(),
        ..Default::default()
    };
    harness.state_mut().open_tab(open, &ctx);
    wait_until_loaded(&mut harness);
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::Tab);
    assert!(shown_file(&mut harness).ends_with("b1"));
    click_text(&mut harness, 700.0, 0);
    type_text(&mut harness, "z");
    for name in ["b1", "b2"] {
        close_window(&mut harness);
        assert!(shown_file(&mut harness).ends_with(name));
        harness.get_by_label("Save").click();
        harness.run();
        assert_ne!(repo.read(name), "one\n");
    }
    assert!(repo.read("b1").contains('z'));
}

#[test]
fn a_new_tab_does_not_offer_a_merge_without_its_output() {
    let repo = anydiff_testutil::TestRepo::new();
    let mut harness = open_merge(&repo, ["1\n", "0\n", "0\n2\n"]);
    press(&mut harness, egui::Modifiers::COMMAND, egui::Key::T);
    let start = harness.state_mut().start_screen().unwrap();
    assert_eq!([&start.left, &start.base, &start.right], ["", "", ""]);
}

#[test]
fn the_cursor_at_the_end_of_a_wide_line_is_in_view() {
    let wide = format!("{}\n", "\u{6f22}".repeat(300));
    let long = format!("{}\n", "abcde".repeat(150));
    for text in [&wide, &long] {
        let repo = anydiff_testutil::TestRepo::new();
        repo.write("a", text).write("b", text);
        let path = |name: &str| repo.path().join(name).display().to_string();
        let mut harness = start_harness(App::start(), [1000.0, 420.0]);
        // The fonts of a test do not have the wide character. The box in its place is narrow, as
        // the glyphs of some system fonts.
        harness
            .ctx
            .set_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Tofu);
        open_from_start(&mut harness, &path("a"), &path("b"));
        let view = harness.state_mut().file_view().unwrap();
        let mut display = view.display();
        display.wrap = false;
        view.set_display(display);
        harness.run();
        click_text(&mut harness, 700.0, 0);
        press(&mut harness, egui::Modifiers::NONE, egui::Key::End);
        assert!(
            harness.output().platform_output.ime.is_some(),
            "the cursor is not on the screen"
        );
    }
}

#[test]
fn a_file_with_shorter_lines_is_in_view() {
    let repo = anydiff_testutil::TestRepo::new();
    let long = format!("{}\n", "abcde".repeat(150));
    repo.write("a", &long).write("b", &long);
    let path = |name: &str| repo.path().join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1000.0, 420.0]);
    open_from_start(&mut harness, &path("a"), &path("b"));
    let view = harness.state_mut().file_view().unwrap();
    let mut display = view.display();
    display.wrap = false;
    view.set_display(display);
    harness.run();
    click_text(&mut harness, 700.0, 0);
    press(&mut harness, egui::Modifiers::NONE, egui::Key::End);
    repo.write("a", "short\n").write("b", "short\n");
    let start = Instant::now();
    while harness
        .state_mut()
        .file_view()
        .unwrap()
        .text(anydiff_app::Side::Right)
        != "short\n"
    {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "not loaded again"
        );
        std::thread::sleep(Duration::from_millis(50));
        harness.step();
    }
    press(&mut harness, egui::Modifiers::NONE, egui::Key::End);
    assert!(harness.output().platform_output.ime.is_some());
    save(&mut harness, "shorter_lines");
}

#[test]
fn esc_closes_the_bars_from_anywhere() {
    use egui::{Key, Modifiers};
    let text = "one\ntwo\n";
    let app = App::from_loaded(Loaded::Files(input("a.txt", text), input("b.txt", text)));
    let mut harness = start_harness(app, [900.0, 400.0]);
    press(&mut harness, Modifiers::COMMAND, Key::F);
    type_text(&mut harness, "two");
    harness.get_by_label("Next").click();
    harness.run();
    click(&mut harness, egui::pos2(700.0, 160.0));
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.query_by_label("Match case").is_none());
    press(&mut harness, Modifiers::COMMAND, GO_TO_LINE);
    type_text(&mut harness, "zz");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert!(harness.query_by_label("Go").is_some());
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.query_by_label("Go").is_none());
}

#[test]
fn the_first_change_after_the_unified_view() {
    let left: String = (1..=400).map(|i| format!("line {i}\n")).collect();
    let mut right = left.clone();
    for line in [5, 200, 390] {
        right = right.replace(&format!("line {line}\n"), "changed\n");
    }
    let app = App::from_loaded(Loaded::Files(input("a", &left), input("b", &right)));
    let mut harness = start_harness(app, [1000.0, 420.0]);
    let state = harness.state_mut();
    state.set_view_mode(anydiff_app::ViewMode::Unified);
    state.file_view().unwrap().set_collapse(SHOW_ALL);
    harness.run();
    while harness.state_mut().file_view().unwrap().unified_top() < 100.0 {
        harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 250.0)));
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        });
        harness.run();
    }
    press(&mut harness, egui::Modifiers::NONE, egui::Key::F7);
    let top = harness.state_mut().file_view().unwrap().unified_top();
    assert!((180.0..205.0).contains(&top), "{top}");
}

#[test]
fn a_long_line_with_many_changed_words_is_drawn_fast() {
    let line = "var a=1,b=\"x\";".repeat(2000) + "\n";
    let time = |right: &str| {
        let app = App::from_loaded(Loaded::Files(input("a", &line), input("b", right)));
        let mut harness = start_harness(app, [1000.0, 420.0]);
        for _ in 0..4 {
            harness.step();
        }
        let start = Instant::now();
        harness.step();
        start.elapsed()
    };
    let (one, many) = (
        time(&line.replacen("b=", "c=", 1)),
        time(&line.replace("b=", "c=")),
    );
    println!("one change {one:?}, many changes {many:?}");
    assert!(many < one * 5 + Duration::from_millis(100));
}

#[test]
fn esc_cancels_the_question_about_unsaved_edits() {
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a", "one\n").write("b", "one\n");
    let mut harness = start_harness(App::start(), [1000.0, 400.0]);
    open_and_edit(&mut harness, repo.path().join("a"), repo.path().join("b"));
    close_window(&mut harness);
    harness.get_by_label("Discard");
    press(&mut harness, egui::Modifiers::NONE, egui::Key::Escape);
    assert!(harness.query_by_label("Discard").is_none());
    assert_eq!(repo.read("b"), "one\n");
    // The window asks again the next time.
    close_window(&mut harness);
    harness.get_by_label("Discard");
}

#[test]
fn history_panel_shows_the_details_of_a_commit_and_what_is_not_committed() {
    use anydiff_app::Side;
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("src/a.txt", "one\n").write("src/b.txt", "b\n");
    repo.commit("Add the files");
    repo.git(&["tag", "v1.0"]);
    repo.write("src/a.txt", "two\n").write("src/b.txt", "bb\n");
    repo.write("docs/notes.md", "notes\n");
    let second = repo.commit(
        "Change both files\n\nThe first paragraph of the message says why the files changed.\n\n- one reason\n- another reason",
    );
    repo.write("src/a.txt", "three\n");
    repo.git(&["add", "src/a.txt"]);
    repo.write("src/a.txt", "four\n");
    let a = real(repo.path())
        .join("src")
        .join("a.txt")
        .display()
        .to_string();

    let mut harness = start_harness(App::start(), [1300.0, 1040.0]);
    open_from_start(&mut harness, &format!("{a}@HEAD"), &a);
    harness.get_by_label(icon::CLOCK_COUNTER_CLOCKWISE).click();
    wait_for_history(&mut harness);
    assert_eq!(harness.state_mut().history().unwrap().entries().len(), 4);

    // The commit has its names, its whole message and all its files.
    harness.get_by_label_contains("Change both files").click();
    harness.step();
    wait_for_history(&mut harness);
    wait_until_loaded(&mut harness);
    harness.get_by_label_contains("another reason");
    harness.get_by_label(&second);
    harness.get_by_label("3 files changed");
    assert!(harness.query_by_label("Committer").is_none());
    save(&mut harness, "history_details");

    // A file of the commit that is not the one on the screen
    harness.get_by_label_contains("src/b.txt").click();
    wait_until_loaded(&mut harness);
    let view = harness.state_mut().file_view().unwrap();
    assert_eq!(
        [view.text(Side::Left), view.text(Side::Right)],
        ["b\n", "bb\n"]
    );

    for (title, sides, writable) in [
        ("Unstaged changes", ["three\n", "four\n"], true),
        ("Staged changes", ["two\n", "three\n"], false),
    ] {
        harness.get_by_label_contains(title).click();
        wait_until_loaded(&mut harness);
        let view = harness.state_mut().file_view().unwrap();
        assert_eq!([view.text(Side::Left), view.text(Side::Right)], sides);
        assert_eq!(view.is_writable(Side::Right), writable);
    }
    save(&mut harness, "history_staged");

    // The header of the details closes them.
    harness.get_by_label_contains("  Details").click();
    harness.run();
    assert!(!harness.state().settings().history_details);
    assert!(harness.query_by_label("1 file changed").is_none());
    save(&mut harness, "history_details_closed");
}

#[test]
fn history_panel_of_a_file_that_git_does_not_track() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit("Add a");
    repo.write("new.txt", "new\n");
    let path = |name: &str| real(repo.path()).join(name).display().to_string();
    let mut harness = start_harness(App::start(), [1300.0, 460.0]);
    open_from_start(&mut harness, &path("a.txt"), &path("new.txt"));
    harness.get_by_label(icon::CLOCK_COUNTER_CLOCKWISE).click();
    wait_for_history(&mut harness);
    let panel = harness.state_mut().history().unwrap();
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.entries().len(), 1);
    harness.get_by_label_contains("Unstaged changes").click();
    wait_until_loaded(&mut harness);
    assert!(harness.state().message().is_none());
}

#[test]
fn the_choice_of_a_version_fits_in_a_small_window() {
    use egui_phosphor::regular as icon;
    let repo = anydiff_testutil::TestRepo::new();
    for i in 0..20 {
        repo.write("a.txt", &format!("{i}\n"));
        repo.commit(&format!("commit {i}"));
    }
    let mut harness = start_harness(App::start(), [820.0, 480.0]);
    harness.ctx.set_theme(egui::Theme::Light);
    harness.state_mut().start_screen().unwrap().left = repo.path().display().to_string();
    harness.run();
    harness
        .get_all_by_label(icon::GIT_BRANCH)
        .next()
        .unwrap()
        .click();
    wait_for_picker(&mut harness);
    harness.get_by_label("Commits").click();
    wait_for_picker(&mut harness);
    save(&mut harness, "picker_small");
    let button = harness.get_by_label("Use").rect();
    assert!(button.bottom() < 480.0, "{button:?}");
    harness.get_by_label("Use").click();
    harness.run();
    assert!(harness.state_mut().point_picker().is_none());
}
