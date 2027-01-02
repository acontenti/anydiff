//! The window: tabs that each hold a comparison, and the preferences they share.

use std::cell::RefCell;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use anydiff_core::{CompareOptions, DiffOptions, Locator};
use egui::{Key, Modifiers, Ui};

use crate::about::About;
use crate::app::{ClosedTab, Loaded, Session, StripTab, TabEvent, TabTarget};
use crate::commands::{Command, Context};
use crate::conflicts::ConflictList;
use crate::file_view::{FileView, ViewMode};
use crate::folder_view::FolderView;
use crate::history_panel::HistoryPanel;
use crate::instance::{self, Open, Registration, Starting};
use crate::palette::{self, Outcome, Palette, Sheet};
use crate::settings::{STORAGE_KEY, Settings};
use crate::settings_window::{self, SettingsWindow, Values};
use crate::start::{Recents, StartScreen};
use crate::text_font::TextFont;
use crate::theme;
use crate::window;

/// The window: one or more tabs, each with a comparison or the start screen.
pub struct App {
    tabs: Vec<Session>,
    active: usize,
    /// The comparisons opened last, shared by the tabs.
    recents: Rc<RefCell<Recents>>,
    /// Fonts and style are set.
    styled: bool,
    /// What the closed tabs showed, the last closed at the end.
    closed: Vec<ClosedTab>,
    /// The command palette, while it is open.
    palette: Option<Palette>,
    /// The sheet of keyboard shortcuts is open.
    sheet: bool,
    /// The About window, while it is open.
    about: Option<About>,
    /// The settings window, while it is open.
    settings: Option<SettingsWindow>,
    /// What had the keyboard before one of these windows opened. It gets it back.
    focus_before: Option<egui::Id>,
    /// What had the keyboard when the mouse button was pressed. The press takes it away.
    focus_at_press: Option<egui::Id>,
    /// The font of the text of the files. None for that of the system.
    text_font: Option<TextFont>,
    /// The comparisons that other anydiff commands send to this window.
    incoming: Option<Incoming>,
    /// The window had the focus in the last frame.
    focused: bool,
    /// The window was asked to close while eframe drew no frames of it.
    close_asked: bool,
    /// The size of the text, 1 for the normal one.
    zoom: f32,
}

/// The comparisons that other anydiff commands send, and the place of the window in the
/// registry of windows that take them.
struct Incoming {
    receiver: Receiver<Open>,
    registration: Registration,
}

/// Key of the tabs of the last session in the storage of eframe.
const TABS_KEY: &str = "anydiff tabs";

/// How many closed tabs Ctrl+Shift+T can open again.
const CLOSED_TABS: usize = 20;

impl App {
    fn with_tab(tab: Session) -> App {
        let recents = Rc::new(RefCell::new(Recents::default()));
        App {
            tabs: vec![tab.with_recents(Rc::clone(&recents))],
            active: 0,
            recents,
            styled: false,
            closed: Vec::new(),
            palette: None,
            sheet: false,
            about: None,
            settings: None,
            focus_before: None,
            focus_at_press: None,
            text_font: None,
            incoming: None,
            focused: false,
            close_asked: false,
            zoom: 1.0,
        }
    }

    /// Takes the comparisons that later anydiff commands send, and opens them in new tabs.
    /// Without a data folder, or if the named pipe or socket cannot be made, the window works
    /// without them.
    pub fn with_listener(mut self, ctx: &egui::Context) -> App {
        if let Some(file) = instance::registry_of_user()
            && let Ok((receiver, registration)) = instance::listen(file, ctx.clone())
        {
            self.incoming = Some(Incoming {
                receiver,
                registration,
            });
        }
        self
    }

    /// Opens a comparison in a new tab and shows it. An empty start screen gives its place to it.
    /// A single side goes to the start screen on the screen if that has no right side yet, and
    /// to a new one otherwise.
    pub fn open_tab(&mut self, open: Open, ctx: &egui::Context) {
        // A window that is about to close stays open for it, and asks about every tab again.
        for tab in &mut self.tabs {
            tab.closing = false;
        }
        if let [side] = open.sides.as_slice() {
            // The first of two files selected together went to an older left side. That one gets
            // its start screen back, and the two are compared in a new tab.
            if let Some(late) = self.tab_mut().take_late_side(open.started) {
                // The same file chosen twice changes nothing.
                if late.side == *side {
                    return;
                }
                if late.new_to_list {
                    let left = crate::start::parse_locator(&late.left);
                    self.recents.borrow_mut().forget(&[left, late.side.clone()]);
                }
                let (mut waiting, mut pair) = (self.tab().new_start(), self.tab().new_start());
                if let Some(start) = waiting.start_screen() {
                    start.left = late.left;
                }
                pair.take_side(&late.side, late.started, ctx);
                self.tabs[self.active] = waiting;
                self.tabs.push(pair);
                self.select(self.tabs.len() - 1, ctx);
            }
            if !self.tab().waits_for_a_side() {
                self.tabs.push(self.tab().new_start());
                self.select(self.tabs.len() - 1, ctx);
            }
            self.tab_mut().take_side(side, open.started, ctx);
            return;
        }
        let tab = match &open.conflicts {
            Some(path) => {
                let found = anydiff_core::Repository::discover(path).ok();
                if found.is_some_and(|(repo, _)| self.show_conflicts_of(repo.root(), ctx)) {
                    return;
                }
                self.tab().conflicts_tab(ConflictList::new(path))
            }
            None => self.tab().incoming(open, ctx),
        };
        if self.tabs.len() == 1 && self.tab().is_empty_start() {
            self.tabs.clear();
            self.active = 0;
        }
        self.tabs.push(tab);
        let last = self.tabs.len() - 1;
        if last == 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                self.tab().window_title.clone(),
            ));
        }
        self.select(last, ctx);
    }

    /// Shows the tab that lists the conflicts of the repository with the working tree `root`.
    /// Returns false if there is none.
    fn show_conflicts_of(&mut self, root: &Path, ctx: &egui::Context) -> bool {
        let mut tabs = self.tabs.iter_mut();
        let Some(index) = tabs.position(|tab| tab.show_conflicts_of(root, ctx)) else {
            return false;
        };
        self.select(index, ctx);
        true
    }

    /// Opens the comparisons that arrived, and brings the window to the front for them.
    /// Lists the window first in the registry when it gets the focus.
    fn take_incoming(&mut self, ctx: &egui::Context) {
        let Some(incoming) = &self.incoming else {
            return;
        };
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(false);
        if focused && !self.focused {
            incoming.registration.put_first();
        }
        self.focused = focused;
        let opens: Vec<Open> = incoming.receiver.try_iter().collect();
        if opens.is_empty() {
            return;
        }
        for open in opens {
            self.open_tab(open, ctx);
        }
        // winit brings a minimized window to the front only after it is restored.
        // On a window that is not minimized, winit does nothing for this command.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// The start screen, with an empty list of recent comparisons.
    pub fn start() -> App {
        App::with_tab(Session::start())
    }

    /// Starts loading both sides on a background thread.
    /// `compare` has the options of a folder comparison.
    pub fn new(
        left: Locator,
        right: Locator,
        options: DiffOptions,
        compare: CompareOptions,
        ctx: &egui::Context,
    ) -> App {
        App::with_tab(Session::new(left, right, options, compare, ctx))
    }

    /// Starts loading the three sides of a merge on a background thread.
    /// The result is saved to `output`.
    pub fn new_merge(
        sides: [Locator; 3],
        output: PathBuf,
        options: DiffOptions,
        ctx: &egui::Context,
    ) -> App {
        App::with_tab(Session::new_merge(sides, output, options, ctx))
    }

    /// An app with both sides already loaded.
    pub fn from_loaded(loaded: Loaded) -> App {
        App::with_tab(Session::from_loaded(loaded))
    }

    /// Sets the options of the comparisons that open.
    pub fn with_options(mut self, options: DiffOptions) -> App {
        self.tabs = self
            .tabs
            .into_iter()
            .map(|tab| tab.with_options(options))
            .collect();
        self
    }

    /// Applies saved preferences: theme, view mode and zoom.
    pub fn with_settings(mut self, settings: &Settings, ctx: &egui::Context) -> App {
        self.tabs = self
            .tabs
            .into_iter()
            .map(|tab| tab.with_settings(settings, ctx))
            .collect();
        self.zoom = settings.zoom;
        self.text_font = settings.text_font.clone();
        self
    }

    /// Keeps the recent comparisons in a file.
    pub fn with_recents(self, recents: Recents) -> App {
        *self.recents.borrow_mut() = recents;
        self
    }

    fn tab(&self) -> &Session {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Session {
        &mut self.tabs[self.active]
    }

    /// The preferences of the tab shown.
    pub fn settings(&self) -> Settings {
        Settings {
            zoom: self.zoom,
            text_font: self.text_font.clone(),
            ..self.tab().settings()
        }
    }

    /// Sets the view mode of the file view of the tab shown.
    pub fn set_view_mode(&mut self, mode: ViewMode) {
        self.tab_mut().set_view_mode(mode);
    }

    /// The folder view of the tab shown, if both sides are folders.
    pub fn folder_view(&mut self) -> Option<&mut FolderView> {
        self.tab_mut().folder_view()
    }

    /// The file view of the tab shown, if one is shown.
    pub fn file_view(&mut self) -> Option<&mut FileView> {
        self.tab_mut().file_view()
    }

    /// The start screen of the tab shown, if it is shown.
    pub fn start_screen(&mut self) -> Option<&mut StartScreen> {
        self.tab_mut().start_screen()
    }

    /// The chooser of a Git point of the tab shown, if it is open.
    pub fn point_picker(&mut self) -> Option<&mut crate::point_picker::PointPicker> {
        self.tab_mut().point_picker()
    }

    /// The history panel of the tab shown, if it is open.
    pub fn history(&mut self) -> Option<&mut HistoryPanel> {
        self.tab_mut().history()
    }

    /// The recent comparisons.
    pub fn recents(&self) -> Vec<Vec<String>> {
        self.recents.borrow().list.clone()
    }

    /// True while the comparison of the tab shown loads.
    pub fn is_loading(&self) -> bool {
        self.tab().is_loading()
    }

    /// The error of the last comparison or side that did not open in the tab shown.
    pub fn message(&self) -> Option<&str> {
        self.tab().message()
    }

    /// True if the file view of the tab shown has edits that are not saved.
    pub fn has_unsaved_edits(&self) -> bool {
        self.tab().has_unsaved_edits()
    }

    /// True while the tab shown shows a file comparison.
    pub fn shows_file(&self) -> bool {
        self.tab().shows_file()
    }

    /// The zoom of the text: 1 is the normal size.
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// The titles of the tabs of the title bar, and the index of the one shown.
    /// A folder comparison has a tab for the folders and one for each file open in a tab.
    pub fn tabs(&self) -> (Vec<String>, usize) {
        let strip = self.strip();
        let shown = self.shown_in_strip(&strip);
        (strip.into_iter().map(|tab| tab.title).collect(), shown)
    }

    /// The tabs of the title bar, with the groups of the folder comparisons.
    fn strip(&self) -> Vec<StripTab> {
        let mut groups = 0;
        let mut strip = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            let group = tab.is_group().then(|| {
                groups += 1;
                groups - 1
            });
            strip.extend(tab.strip_tabs(index, group));
        }
        strip
    }

    /// The tab of the title bar that is on the screen.
    fn shown_target(&self) -> TabTarget {
        TabTarget {
            session: self.active,
            file: self.tab().file_tab(),
        }
    }

    /// The index in `strip` of the tab on the screen.
    fn shown_in_strip(&self, strip: &[StripTab]) -> usize {
        let shown = self.shown_target();
        strip
            .iter()
            .position(|tab| tab.target == shown)
            .unwrap_or(0)
    }

    /// The tab of the title bar after the one on the screen, or before it if not `forward`.
    fn neighbour_tab(&self, forward: bool) -> TabTarget {
        let strip = self.strip();
        let count = strip.len();
        let shown = self.shown_in_strip(&strip);
        let next = if forward {
            (shown + 1) % count
        } else {
            (shown + count - 1) % count
        };
        strip[next].target
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if cfg!(target_os = "macos") {
            ctx.input_mut(|i| crate::mac_keys::translate(&mut i.events));
        }
        #[cfg(target_os = "macos")]
        let chosen = crate::menu::take_chosen(&ctx);
        #[cfg(not(target_os = "macos"))]
        let chosen = None;
        let zoom = self.zoom;
        self.tab_mut().follow_zoom(zoom);
        if !self.styled {
            theme::setup(&ctx, zoom, self.text_font.as_ref());
            self.styled = true;
        }
        self.close_window_after_questions(&ctx);
        let context = self.context();
        // The palette and the sheet take their keys before the tab, which also uses Esc and Enter.
        let mut command = None;
        if let Some(palette) = &mut self.palette {
            match palette.take_keys(&ctx, &context) {
                Outcome::Stay => {}
                Outcome::Close => self.palette = None,
                Outcome::Run(chosen) => {
                    self.palette = None;
                    command = Some(chosen);
                }
            }
        } else if self.sheet && palette::take_sheet_keys(&ctx) {
            self.sheet = false;
        } else if let Some(about) = &mut self.about
            && about.take_keys(&ctx)
        {
            self.about = None;
        } else if self.settings.is_some() && settings_window::take_keys(&ctx) {
            self.settings = None;
        }
        let (palette_key, sheet_key, settings_key) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::P),
                i.consume_key(Modifiers::NONE, Key::F1),
                i.consume_key(Modifiers::COMMAND, Key::Comma),
            )
        });
        let overlay = self.has_overlay();
        if ctx.input(|i| i.pointer.any_pressed()) {
            self.focus_at_press = ctx.memory(|m| m.focused());
        }
        // In the frame that closes a window, egui still keeps the keyboard from what is under it.
        if !overlay && self.focus_before.is_some() {
            if crate::app::dialog_is_open(&ctx) {
                ctx.request_repaint();
            } else if let Some(id) = self.focus_before.take()
                && ctx.memory(|m| m.focused().is_none())
            {
                // A command of the palette can have given it to a field, as that of Find.
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        // A question of the tab, such as the one about unsaved edits, is answered first.
        let question = !overlay && crate::app::dialog_is_open(&ctx);
        if !overlay && !question {
            command = command.or(chosen);
        }
        if palette_key && !question {
            command = Some(Command::Palette);
        } else if sheet_key && !question {
            command = Some(Command::Shortcuts);
        } else if settings_key && !question {
            command = Some(Command::Settings);
        }
        // A window that a merge tool waits for stays on its merge.
        let free = !self.tab().is_merge_tool();
        let shown = self.shown_target();
        let (next, previous) = (self.neighbour_tab(true), self.neighbour_tab(false));
        let keys = ctx.input_mut(|i| {
            if !free || overlay || question {
                None
            } else if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T) {
                Some(TabEvent::Reopen)
            } else if i.consume_key(Modifiers::COMMAND, Key::T) {
                Some(TabEvent::New)
            } else if i.consume_key(Modifiers::COMMAND, Key::W) {
                Some(TabEvent::Close(shown))
            } else if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab) {
                Some(TabEvent::Select(previous))
            } else if i.consume_key(Modifiers::COMMAND, Key::Tab) {
                Some(TabEvent::Select(next))
            } else {
                None
            }
        });
        let strip = self.strip();
        let index = self.shown_in_strip(&strip);
        let drawn: Vec<(String, TabTarget)> = strip
            .iter()
            .map(|tab| (tab.title.clone(), tab.target))
            .collect();
        let tab = self.tab_mut();
        tab.strip = strip;
        tab.strip_index = index;
        tab.show(ui);
        let mut event = keys.or(tab.tab_event.take());
        command = command.or(tab.command.take());
        if let Some(palette) = &mut self.palette {
            match palette.show(&ctx, &context) {
                Outcome::Stay => {}
                Outcome::Close => self.palette = None,
                Outcome::Run(chosen) => {
                    self.palette = None;
                    command = Some(chosen);
                }
            }
        }
        if self.sheet {
            match palette::show_sheet(&ctx) {
                Sheet::Stay => {}
                Sheet::Close => self.sheet = false,
                Sheet::About => command = Some(Command::About),
            }
        }
        if let Some(about) = &mut self.about
            && about.show(&ctx)
        {
            self.about = None;
        }
        self.show_settings(&ctx);
        if let Some(command) = command.filter(|c| c.available(&context)) {
            let clicked = ctx.input(|i| i.pointer.any_released());
            let at_press = self.focus_at_press.filter(|_| clicked);
            let focused = ctx.memory(|m| m.focused()).or(at_press);
            event = event.or(self.run_command(command, &ctx));
            if !overlay && self.has_overlay() {
                self.focus_before = focused;
            }
        }
        // The text of the window has one size for all the tabs.
        self.zoom = self.tab().zoom();
        match event {
            Some(TabEvent::New) => {
                let tab = self.tab().new_tab();
                self.tabs.push(tab);
                self.select(self.tabs.len() - 1, &ctx);
            }
            Some(TabEvent::Reopen) => {
                let mut closed = self.closed.pop();
                if let Some(ClosedTab::Conflicts(root)) = &closed
                    && self.show_conflicts_of(root, &ctx)
                {
                    closed = None;
                }
                if let Some(closed) = closed {
                    let tab = self.tab().reopen(closed, &ctx);
                    // An empty start screen gives its place to the tab.
                    if self.tabs.len() == 1 && self.tab().is_empty_start() {
                        self.tabs.clear();
                        self.active = 0;
                    }
                    self.tabs.push(tab);
                    let last = self.tabs.len() - 1;
                    if last == 0 {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                            self.tab().window_title.clone(),
                        ));
                    }
                    self.select(last, &ctx);
                }
            }
            Some(TabEvent::Select(target)) if target.session < self.tabs.len() => {
                self.select(target.session, &ctx);
                if self.tab().is_group() {
                    self.tab_mut().select_file_tab(target.file, &ctx);
                }
            }
            Some(TabEvent::Close(target)) if target.session < self.tabs.len() => {
                self.select(target.session, &ctx);
                match target.file {
                    Some(file) => self.tab_mut().close_file_tab(file, &ctx),
                    None => self.tab_mut().ask_to_close_tab(),
                }
            }
            _ => {}
        }
        if let Some(sides) = self.tab_mut().new_comparison.take() {
            let tab = self.tab().comparison_tab(sides, &ctx);
            self.tabs.push(tab);
            self.select(self.tabs.len() - 1, &ctx);
        }
        if let Some(path) = self.tab_mut().list_conflicts.take() {
            let open = Open {
                conflicts: Some(path),
                ..Open::default()
            };
            self.open_tab(open, &ctx);
        }
        self.remove_closed_tabs(&ctx);
        // The next time that the window closes, it asks about every tab again.
        if std::mem::take(&mut self.tab_mut().stay_open) {
            for tab in &mut self.tabs {
                tab.closing = false;
            }
        }
        // Tabs that changed after the title bar was drawn are drawn again.
        let strip = self.strip();
        let now: Vec<(String, TabTarget)> = strip
            .iter()
            .map(|tab| (tab.title.clone(), tab.target))
            .collect();
        if now != drawn || self.shown_in_strip(&strip) != index {
            ctx.request_repaint();
        }
    }

    /// True if the palette, the sheet of keys, the About window or the settings are open.
    fn has_overlay(&self) -> bool {
        self.palette.is_some() || self.sheet || self.about.is_some() || self.settings.is_some()
    }

    /// Draws the settings window, if it is open, and applies what it changes to every tab.
    fn show_settings(&mut self, ctx: &egui::Context) {
        let now = self.settings();
        let Some(window) = &mut self.settings else {
            return;
        };
        let old = Values {
            theme: ctx.options(|o| o.theme_preference),
            zoom: now.zoom,
            display: now.display,
            restore_tabs: now.restore_tabs,
            text_font: now.text_font,
        };
        let mut new = old.clone();
        if window.show(ctx, &mut new) {
            self.settings = None;
        }
        if new.theme != old.theme {
            ctx.set_theme(new.theme);
        }
        if new.zoom != old.zoom {
            self.tab_mut().set_zoom(new.zoom, ctx);
        }
        if new.display != old.display {
            for tab in &mut self.tabs {
                tab.change_display(old.display, new.display);
            }
            crate::text::set_tab_width(new.display.tab_width);
        }
        if new.text_font != old.text_font {
            theme::set_fonts(ctx, new.text_font.as_ref());
            self.text_font = new.text_font;
        }
        self.tab().restore_tabs.set(new.restore_tabs);
    }

    /// The tabs that can be opened again in the next session, one line each, and the line of
    /// the tab that was shown first: `active N`.
    pub fn session_text(&self) -> String {
        let mut lines = Vec::new();
        let mut active = 0;
        for (index, tab) in self.tabs.iter().enumerate() {
            if let Some(line) = tab.closed_tab().and_then(|closed| closed.to_line()) {
                if index == self.active {
                    active = lines.len();
                }
                lines.push(line);
            }
        }
        format!("active {active}\n{}", lines.join("\n"))
    }

    /// Opens the tabs of the last session, as `session_text` wrote them, in place of the start
    /// screen. Without tabs to open, the start screen stays.
    pub fn with_session(mut self, text: &str, ctx: &egui::Context) -> App {
        let mut active = 0;
        let mut closed = Vec::new();
        for line in text.lines() {
            match line.strip_prefix("active ") {
                Some(index) => active = index.trim().parse().unwrap_or(0),
                None => closed.extend(ClosedTab::from_line(line)),
            }
        }
        if closed.is_empty() {
            return self;
        }
        let start = self.tab().new_tab();
        self.tabs = closed
            .into_iter()
            .map(|closed| start.reopen(closed, ctx))
            .collect();
        self.active = active.min(self.tabs.len() - 1);
        self
    }

    /// What is on the screen, for the commands that can run.
    fn context(&self) -> Context {
        Context {
            tabs: self.strip().len() > 1,
            closed_tabs: !self.closed.is_empty(),
            ..self.tab().context()
        }
    }

    /// Tells the menu bar which commands can run now, and which are on.
    #[cfg(target_os = "macos")]
    fn update_menu(&mut self, ctx: &egui::Context) {
        let context = self.context();
        let blocked = crate::app::dialog_is_open(ctx);
        let available = Command::ALL
            .into_iter()
            .filter(|command| !blocked && command.available(&context))
            .collect();
        crate::menu::update(available, self.tab_mut().checked_commands());
    }

    /// Runs a command of the palette or of its keys. The commands of the tabs come back as
    /// events, which the tabs then handle.
    fn run_command(&mut self, command: Command, ctx: &egui::Context) -> Option<TabEvent> {
        match command {
            Command::Palette => {
                self.sheet = false;
                self.about = None;
                self.settings = None;
                self.palette = match self.palette {
                    Some(_) => None,
                    None => Some(Palette::new()),
                };
            }
            Command::Shortcuts => {
                self.palette = None;
                self.about = None;
                self.settings = None;
                self.sheet = !self.sheet;
            }
            Command::About => {
                self.palette = None;
                self.sheet = false;
                self.settings = None;
                self.about = Some(About::default());
            }
            Command::Settings => {
                self.palette = None;
                self.sheet = false;
                self.about = None;
                self.settings = match self.settings {
                    Some(_) => None,
                    None => Some(SettingsWindow::default()),
                };
            }
            Command::NewTab => return Some(TabEvent::New),
            Command::CloseTab => return Some(TabEvent::Close(self.shown_target())),
            Command::ReopenTab => return Some(TabEvent::Reopen),
            Command::NextTab => return Some(TabEvent::Select(self.neighbour_tab(true))),
            Command::PreviousTab => return Some(TabEvent::Select(self.neighbour_tab(false))),
            _ => self.tab_mut().run_command(command, ctx),
        }
        None
    }

    /// Shows a tab.
    fn select(&mut self, index: usize, ctx: &egui::Context) {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                self.tab().window_title.clone(),
            ));
        }
    }

    /// Removes the tabs that the user closed. The last tab is replaced with the start screen. If it
    /// is an empty start screen, the window closes.
    fn remove_closed_tabs(&mut self, ctx: &egui::Context) {
        if self.tabs.len() == 1 && self.tab().is_empty_start() {
            if std::mem::take(&mut self.tab_mut().close_tab) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.close_tab) else {
            return;
        };
        let closed = self.tabs.remove(index);
        if let Some(reopen) = closed.closed_tab() {
            if self.closed.len() == CLOSED_TABS {
                self.closed.remove(0);
            }
            self.closed.push(reopen);
        }
        if self.tabs.is_empty() {
            self.tabs.push(closed.new_start());
        }
        self.active = if index < self.active || self.active >= self.tabs.len() {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.active = self.active.min(self.tabs.len() - 1);
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
            self.tab().window_title.clone(),
        ));
    }

    /// When the window is asked to close, shows each tab with unsaved edits in turn and asks
    /// about them. The window closes when no tab is left to ask about.
    fn close_window_after_questions(&mut self, ctx: &egui::Context) {
        let asked = std::mem::take(&mut self.close_asked);
        if !asked && !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if let Some(index) = self.tab_to_ask_about() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.select(index, ctx);
            self.tab_mut().ask_before_closing();
        }
    }

    /// The first tab with unsaved edits that the user has not decided about.
    fn tab_to_ask_about(&self) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.has_unsaved_edits() && !tab.closing)
    }

    /// Shows the window again if it is asked to close with unsaved edits. eframe draws no frame of
    /// a minimized window, so the question could not appear and the window would close.
    fn show_before_closing(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.tab_to_ask_about().is_some() {
            self.close_asked = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }
}

impl eframe::App for App {
    /// eframe calls this before each frame, and also while the window is minimized.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.take_incoming(ctx);
        self.show_before_closing(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
        #[cfg(target_os = "macos")]
        self.update_menu(ui.ctx());
        // The exit code of a merge tool tells if the merge is done, so its window closes first.
        #[cfg(target_os = "macos")]
        crate::quit::set_at_once(
            !self
                .tabs
                .iter()
                .any(|tab| tab.has_unsaved_edits() || tab.is_merge_tool()),
        );
    }

    #[cfg(windows)]
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        crate::alt_codes::add_to(ctx, input);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(STORAGE_KEY, self.settings().to_text());
        // A window that a merge tool opened is not a session to open again.
        if !self.tabs.iter().any(Session::is_merge_tool) {
            storage.set_string(TABS_KEY, self.session_text());
        }
    }

    /// The window keeps only its preferences, not the state of every widget.
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

/// Opens the window and blocks until it is closed.
/// With two sides the window compares them, with three sides and an output it merges them,
/// and without sides it shows the start screen.
/// Without options the window uses the options saved by its last run.
/// With one side the start screen has it as the left side.
/// With `listen` the window also opens the comparisons that later anydiff commands send.
/// The lock `starting` ends when the window takes them.
pub fn run(open: Open, listen: bool, starting: Option<Starting>) -> Result<(), String> {
    let title = match (open.sides.as_slice(), &open.output) {
        ([left, right], _) => format!("{left}  vs  {right}  - anydiff"),
        ([_, _, _], Some(output)) => format!("Merge into {}  - anydiff", output.display()),
        _ => "anydiff".to_string(),
    };
    let restore = open.sides.is_empty() && open.conflicts.is_none();
    eframe::run_native(
        "anydiff",
        native_options(title),
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            {
                crate::quit::watch(&cc.egui_ctx);
                crate::menu::install(&cc.egui_ctx);
            }
            let settings = Settings::load(cc.storage);
            let options = open.options.unwrap_or(settings.options);
            let ctx = &cc.egui_ctx;
            let app = match (open.sides.as_slice(), open.output.clone()) {
                ([left, right], _) if !open.missing_ok => {
                    let compare = open.compare.clone().unwrap_or_default();
                    App::new(left.clone(), right.clone(), options, compare, ctx)
                }
                ([left, base, right], Some(output)) => App::new_merge(
                    [left.clone(), base.clone(), right.clone()],
                    output,
                    options,
                    ctx,
                ),
                _ => App::start().with_options(options),
            };
            let mut app = app
                .with_recents(Recents::of_user())
                .with_settings(&settings, ctx);
            // Without files, the tabs of the last session open again if the user wants them.
            if restore
                && settings.restore_tabs
                && let Some(text) = cc.storage.and_then(|s| s.get_string(TABS_KEY))
            {
                app = app.with_session(&text, ctx);
            }
            if let [side] = open.sides.as_slice() {
                app.tab_mut().take_side(side, open.started, ctx);
            } else if open.missing_ok || open.conflicts.is_some() {
                app.open_tab(open, ctx);
            }
            if listen {
                app = app.with_listener(ctx);
            }
            drop(starting);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}

/// Opens a merge window and blocks until it is closed.
/// Returns true if the result was saved without unresolved conflicts and not edited after.
pub fn run_merge(
    sides: [Locator; 3],
    output: PathBuf,
    options: Option<DiffOptions>,
) -> Result<bool, String> {
    let title = format!("Merge into {}  - anydiff", output.display());
    let outcome = Arc::new(AtomicBool::new(false));
    let shared = Arc::clone(&outcome);
    eframe::run_native(
        "anydiff",
        native_options(title),
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            {
                crate::quit::watch(&cc.egui_ctx);
                crate::menu::install(&cc.egui_ctx);
            }
            let settings = Settings::load(cc.storage);
            let options = options.unwrap_or(settings.options);
            let mut app = App::new_merge(sides, output, options, &cc.egui_ctx)
                .with_settings(&settings, &cc.egui_ctx);
            app.tab_mut().set_merge_outcome(shared);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())?;
    Ok(outcome.load(Ordering::Relaxed))
}

fn native_options(title: String) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: {
            let builder = egui::ViewportBuilder::default()
                .with_inner_size([1400.0, 900.0])
                .with_min_inner_size([640.0, 360.0]);
            // eframe gives the first title to the menu of the application too. The window gets
            // that of the comparison when it is loaded.
            let builder = if cfg!(target_os = "macos") {
                builder
            } else {
                builder.with_title(title)
            };
            // The title bar of the app takes the place of that of the system. On macOS it is
            // under the buttons of the system.
            let builder = if window::SYSTEM_BUTTONS {
                builder
                    .with_fullsize_content_view(true)
                    .with_titlebar_shown(false)
                    .with_title_shown(false)
            } else {
                builder.with_decorations(false)
            };
            match window::icon() {
                Some(icon) => builder.with_icon(icon),
                None => builder,
            }
        },
        #[cfg(windows)]
        event_loop_builder: Some(Box::new(crate::alt_codes::watch)),
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_default_menu(false);
        })),
        ..Default::default()
    }
}
