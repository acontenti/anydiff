use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, Event, Key, Modifiers, ViewportCommand};
use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, NSObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSMenu,
    NSMenuItem,
};
use objc2_foundation::{NSString, ns_string};

use crate::commands::Command;

const SHIFT: Modifiers = Modifiers::SHIFT;
const CMD: Modifiers = Modifiers::COMMAND;
const SHIFT_CMD: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};
const ALT_CMD: Modifiers = Modifiers {
    alt: true,
    ..Modifiers::COMMAND
};
const SHIFT_CTRL: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::CTRL
};
const UP: &str = "\u{f700}";
const DOWN: &str = "\u{f701}";
const LEFT: &str = "\u{f702}";
const RIGHT: &str = "\u{f703}";
const BACKSPACE: &str = "\u{8}";
const CTRL_CMD: Modifiers = Modifiers {
    ctrl: true,
    ..Modifiers::COMMAND
};
const SHIFT_CTRL_CMD: Modifiers = Modifiers {
    shift: true,
    ..CTRL_CMD
};

/// What an item does.
#[derive(Clone, Copy)]
enum Action {
    /// A command without keys.
    Run(Command),
    /// The same as the keys of a command, as the window reads them.
    Press(Command, Key, Modifiers),
    /// The same as keys that belong to the text or the field with the focus.
    Edit(Key, Modifiers),
    Cut,
    Copy,
    Paste,
}
use Action::*;

enum Item {
    Line,
    /// A title, its keys in the menu and what it does.
    Ours(&'static str, &'static str, Modifiers, Action),
    /// An item that AppKit runs.
    System(&'static str, &'static str, Modifiers, Sel),
}
use Item::*;

const NONE: Modifiers = Modifiers::NONE;

/// The menus, in order. The first is the one of the application.
fn menus() -> [(&'static str, Vec<Item>); 7] {
    use Command as C;
    let run = |title, command| Ours(title, "", NONE, Run(command));
    [
        (
            "anydiff",
            vec![
                run("About anydiff", C::About),
                Line,
                Ours("Settings…", ",", CMD, Press(C::Settings, Key::Comma, CMD)),
                Line,
                System("Hide anydiff", "h", CMD, sel!(hide:)),
                System("Hide Others", "h", ALT_CMD, sel!(hideOtherApplications:)),
                System("Show All", "", NONE, sel!(unhideAllApplications:)),
                Line,
                System("Quit anydiff", "q", CMD, sel!(terminate:)),
            ],
        ),
        (
            "File",
            vec![
                Ours("New Tab", "t", CMD, Press(C::NewTab, Key::T, CMD)),
                Ours(
                    "Reopen Closed Tab",
                    "t",
                    SHIFT_CMD,
                    Press(C::ReopenTab, Key::T, SHIFT_CMD),
                ),
                Line,
                run("Change Left Side…", C::ChangeLeft),
                run("Change Right Side…", C::ChangeRight),
                run("Swap Sides", C::SwapSides),
                Ours(
                    "Compare Folders Again",
                    "r",
                    CMD,
                    Press(C::Refresh, Key::F5, NONE),
                ),
                Line,
                Ours("Save", "s", CMD, Press(C::Save, Key::S, CMD)),
                run("Copy as Patch", C::CopyPatch),
                run("Save as Patch…", C::SavePatch),
                Line,
                Ours("Close Tab", "w", CMD, Press(C::CloseTab, Key::W, CMD)),
            ],
        ),
        (
            "Edit",
            vec![
                Ours("Undo", "z", CMD, Edit(Key::Z, CMD)),
                Ours("Redo", "z", SHIFT_CMD, Edit(Key::Z, SHIFT_CMD)),
                Line,
                System("Cut", "x", CMD, sel!(cut:)),
                System("Copy", "c", CMD, sel!(copy:)),
                System("Paste", "v", CMD, sel!(paste:)),
                System("Select All", "a", CMD, sel!(selectAll:)),
                Line,
                Ours("Find…", "f", CMD, Press(C::Find, Key::F, CMD)),
                Ours("Replace…", "f", ALT_CMD, Press(C::Replace, Key::H, CMD)),
                Ours("Find in Files…", "f", SHIFT_CMD, Run(C::FindInFiles)),
                Ours("Find Next", "g", CMD, Press(C::FindNext, Key::F3, NONE)),
                Ours(
                    "Find Previous",
                    "g",
                    SHIFT_CMD,
                    Press(C::FindPrevious, Key::F3, SHIFT),
                ),
                Line,
                Ours("Accept Left Change", RIGHT, CTRL_CMD, Run(C::TakeLeft)),
                Ours("Accept Right Change", LEFT, CTRL_CMD, Run(C::TakeRight)),
                Ours("Append Left Change", RIGHT, SHIFT_CTRL_CMD, Run(C::AddLeft)),
                Ours(
                    "Append Right Change",
                    LEFT,
                    SHIFT_CTRL_CMD,
                    Run(C::AddRight),
                ),
                Ours("Ignore Change", BACKSPACE, CTRL_CMD, Run(C::LeaveOut)),
                run("Apply Non-Conflicting Changes", C::ApplyNonConflicting),
            ],
        ),
        (
            "View",
            vec![
                run("Side by Side", C::SideBySide),
                run("Unified", C::Unified),
                Line,
                Ours("File List", "b", CMD, Press(C::FilesPanel, Key::B, CMD)),
                run("History", C::History),
                run("Folders", C::ShowFolders),
                Line,
                run("Wrap Lines", C::WrapLines),
                run("Spaces and Tabs", C::ShowWhitespace),
                run("Scroll Sides Together", C::ScrollTogether),
                Line,
                Ours("Larger Text", "+", CMD, Press(C::ZoomIn, Key::Plus, CMD)),
                Ours("Smaller Text", "-", CMD, Press(C::ZoomOut, Key::Minus, CMD)),
                Ours("Normal Size", "0", CMD, Press(C::ZoomReset, Key::Num0, CMD)),
                run("Next Theme", C::Theme),
                Line,
                System(
                    "Full Screen",
                    "f",
                    Modifiers {
                        ctrl: true,
                        ..Modifiers::COMMAND
                    },
                    sel!(toggleFullScreen:),
                ),
            ],
        ),
        (
            "Go",
            vec![
                Ours(
                    "Next Change",
                    DOWN,
                    ALT_CMD,
                    Press(C::NextChange, Key::F7, NONE),
                ),
                Ours(
                    "Previous Change",
                    UP,
                    ALT_CMD,
                    Press(C::PreviousChange, Key::F7, SHIFT),
                ),
                Ours("Line…", "l", CMD, Press(C::GoToLine, Key::G, CMD)),
                Line,
                Ours(
                    "Next File",
                    DOWN,
                    Modifiers::ALT,
                    Press(C::NextFile, Key::ArrowDown, Modifiers::ALT),
                ),
                Ours(
                    "Previous File",
                    UP,
                    Modifiers::ALT,
                    Press(C::PreviousFile, Key::ArrowUp, Modifiers::ALT),
                ),
            ],
        ),
        (
            "Window",
            vec![
                System("Minimize", "m", CMD, sel!(performMiniaturize:)),
                System("Zoom", "", NONE, sel!(performZoom:)),
                Line,
                Ours(
                    "Next Tab",
                    "\t",
                    Modifiers::CTRL,
                    Press(C::NextTab, Key::Tab, CMD),
                ),
                Ours(
                    "Previous Tab",
                    "\t",
                    SHIFT_CTRL,
                    Press(C::PreviousTab, Key::Tab, SHIFT_CMD),
                ),
                Line,
                System("Bring All to Front", "", NONE, sel!(arrangeInFront:)),
            ],
        ),
        (
            "Help",
            vec![
                Ours(
                    "Keyboard Shortcuts",
                    "/",
                    CMD,
                    Press(C::Shortcuts, Key::F1, NONE),
                ),
                Ours(
                    "Find a Command…",
                    "p",
                    SHIFT_CMD,
                    Press(C::Palette, Key::P, SHIFT_CMD),
                ),
            ],
        ),
    ]
}

/// What the items of the clipboard do in the window. In a dialog of the system its text field does
/// the same, so the items have no target. Undo and redo have one, as the window of AppKit takes
/// them first and has nothing to undo.
fn edits() -> [(Sel, Action); 4] {
    [
        (sel!(cut:), Cut),
        (sel!(copy:), Copy),
        (sel!(paste:), Paste),
        (sel!(selectAll:), Edit(Key::A, CMD)),
    ]
}

static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

type EditMethod = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject);

/// The method of the items of the clipboard. AppKit calls it when no text field takes the item.
unsafe extern "C-unwind" fn edit(_delegate: &AnyObject, selector: Sel, _item: *mut AnyObject) {
    let chosen = edits().into_iter().find(|(sel, _)| *sel == selector);
    if let Some((_, action)) = chosen {
        choose(action);
    }
}

fn choose(action: Action) {
    with_state(|state| state.chosen.push(action));
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
}

/// What the menus show and what was chosen in them.
#[derive(Default)]
struct State {
    /// The commands that can run now.
    available: Vec<Command>,
    /// The commands with a check mark: views and options that are on.
    checked: Vec<Command>,
    chosen: Vec<Action>,
}

static STATE: Mutex<State> = Mutex::new(State {
    available: Vec::new(),
    checked: Vec::new(),
    chosen: Vec::new(),
});

fn with_state<T>(run: impl FnOnce(&mut State) -> T) -> T {
    run(&mut STATE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Sets the check mark of an item. Returns true if its command can run now.
fn show_state(item: &NSMenuItem, command: Command) -> bool {
    with_state(|state| {
        item.setState(if state.checked.contains(&command) {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        let available = |command| state.available.contains(&command);
        // Cmd+F filters the files where there is no text.
        available(command) || (command == Command::Find && available(Command::FilterFiles))
    })
}

struct Ivars {
    /// The action of each item, by its tag.
    actions: Vec<Action>,
}

define_class!(
    // SAFETY: NSObject has no requirements for its subclasses, and the class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AnydiffMenuTarget"]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            if let Some(&action) = self.action(item) {
                choose(action);
            }
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            match self.action(item) {
                Some(Run(command) | Press(command, ..)) => show_state(item, *command),
                _ => true,
            }
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, ivars: Ivars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: init of NSObject has no arguments and returns the object.
        unsafe { msg_send![super(this), init] }
    }

    fn action(&self, item: &NSMenuItem) -> Option<&Action> {
        self.ivars().actions.get(usize::try_from(item.tag()).ok()?)
    }
}

/// Puts the menus of anydiff in the menu bar. Call it when the event loop runs.
pub fn install(ctx: &egui::Context) {
    let mtm = MainThreadMarker::new().expect("the window is on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let _ = CONTEXT.set(ctx.clone());
    if let Some(delegate) = app.delegate() {
        let object: &AnyObject = (*delegate).as_ref();
        let class = std::ptr::from_ref(object.class()).cast_mut();
        for (selector, _) in edits() {
            // SAFETY: the function has the arguments of an action, which the type string
            // describes: nothing returned, self, the selector and an object.
            unsafe {
                let method = std::mem::transmute::<EditMethod, Imp>(edit);
                class_addMethod(class, selector, method, c"v@:@".as_ptr());
            }
        }
    }
    let menus = menus();
    let actions = menus
        .iter()
        .flat_map(|(_, items)| items)
        .filter_map(|item| match item {
            Ours(.., action) => Some(*action),
            _ => None,
        })
        .collect();
    let target = Target::new(mtm, Ivars { actions });
    let bar = NSMenu::new(mtm);
    let mut tag = 0;
    for (title, items) in &menus {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        for item in items {
            let (title, keys, modifiers, action) = match item {
                Line => {
                    menu.addItem(&NSMenuItem::separatorItem(mtm));
                    continue;
                }
                Ours(title, keys, modifiers, _) => (title, keys, modifiers, sel!(choose:)),
                System(title, keys, modifiers, action) => (title, keys, modifiers, *action),
            };
            // SAFETY: the target or the responders of AppKit have the method, which takes the
            // item that was chosen.
            let entry = unsafe {
                menu.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(title),
                    Some(action),
                    &NSString::from_str(keys),
                )
            };
            entry.setKeyEquivalentModifierMask(flags(*modifiers));
            if matches!(item, Ours(..)) {
                // SAFETY: the target is never freed, as an item does not keep it.
                unsafe { entry.setTarget(Some(&target)) };
                entry.setTag(tag);
                tag += 1;
            }
        }
        let entry = NSMenuItem::new(mtm);
        entry.setSubmenu(Some(&menu));
        bar.addItem(&entry);
        match *title {
            "Window" => app.setWindowsMenu(Some(&menu)),
            "Help" => app.setHelpMenu(Some(&menu)),
            _ => {}
        }
    }
    bar.setTitle(ns_string!("anydiff"));
    app.setMainMenu(Some(&bar));
    std::mem::forget(target);
}

fn flags(modifiers: Modifiers) -> NSEventModifierFlags {
    let mut flags = NSEventModifierFlags::empty();
    for (on, flag) in [
        (modifiers.ctrl, NSEventModifierFlags::Control),
        (modifiers.alt, NSEventModifierFlags::Option),
        (modifiers.shift, NSEventModifierFlags::Shift),
        (modifiers.command, NSEventModifierFlags::Command),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// Tells the menus what can be chosen, and what has a check mark.
pub fn update(available: Vec<Command>, checked: Vec<Command>) {
    with_state(|state| {
        state.available = available;
        state.checked = checked;
    });
}

/// Gives the window what was chosen in the menus since the last frame: keys and edits as events of
/// the frame, and the last command without keys as the result.
pub fn take_chosen(ctx: &egui::Context) -> Option<Command> {
    let mut command = None;
    for action in with_state(|state| std::mem::take(&mut state.chosen)) {
        let event = match action {
            Run(chosen) => {
                command = Some(chosen);
                continue;
            }
            Press(_, key, modifiers) | Edit(key, modifiers) => Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            },
            Cut => Event::Cut,
            Copy => Event::Copy,
            Paste => {
                ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                continue;
            }
        };
        ctx.input_mut(|i| i.events.push(event));
    }
    command
}
