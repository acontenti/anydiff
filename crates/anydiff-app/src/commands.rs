//! The commands of the window, with their names and keys: the keyboard shortcuts sheet (F1)
//! lists them, and the command palette (Ctrl+Shift+P) finds and runs them by name.

/// A command that the palette can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PreviousTab,
    Shortcuts,
    Palette,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Theme,
    Settings,
    About,
    SwapSides,
    ChangeLeft,
    ChangeRight,
    History,
    FilesPanel,
    NextFile,
    PreviousFile,
    ShowFolders,
    Refresh,
    FilterFiles,
    FindInFiles,
    ExpandFolders,
    CollapseFolders,
    NextChange,
    PreviousChange,
    TakeLeft,
    TakeRight,
    AddLeft,
    AddRight,
    LeaveOut,
    Find,
    Replace,
    FindNext,
    FindPrevious,
    GoToLine,
    Save,
    CopyPatch,
    SavePatch,
    Undo,
    Redo,
    SideBySide,
    Unified,
    CollapseUnchanged,
    CompareWhitespace,
    TrimWhitespace,
    IgnoreWhitespace,
    IgnoreLineEndings,
    IgnoreCase,
    ShowWhitespace,
    WrapLines,
    ScrollTogether,
    MovedLines,
    Blame,
    TabWidth2,
    TabWidth4,
    TabWidth8,
    ApplyNonConflicting,
    RestoreTabs,
}

/// What is on the screen, which decides the commands that can run.
#[derive(Debug, Clone, Copy, Default)]
pub struct Context {
    /// More than one tab.
    pub tabs: bool,
    /// A closed tab can be opened again.
    pub closed_tabs: bool,
    /// A merge tool waits for this window: it stays on its merge.
    pub merge_tool: bool,
    /// A folder comparison, with or without a file of it over it.
    pub folders: bool,
    /// A list of conflicts, with or without a file of it over it.
    pub conflicts: bool,
    /// A file comparison or a merge.
    pub file: bool,
    /// The file is a merge.
    pub merge: bool,
    /// The file is text, not images or bytes.
    pub text: bool,
    /// The sides of the comparison on the screen are known.
    pub sides: bool,
    /// The right side is a file whose history can be shown.
    pub history: bool,
}

use Command::*;

impl Command {
    /// Every command, in the order of the sheet.
    pub const ALL: [Command; 61] = [
        Palette,
        Shortcuts,
        NewTab,
        CloseTab,
        ReopenTab,
        NextTab,
        PreviousTab,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        Theme,
        Settings,
        About,
        SwapSides,
        ChangeLeft,
        ChangeRight,
        History,
        FilesPanel,
        NextFile,
        PreviousFile,
        ShowFolders,
        Refresh,
        FilterFiles,
        FindInFiles,
        ExpandFolders,
        CollapseFolders,
        NextChange,
        PreviousChange,
        TakeLeft,
        TakeRight,
        AddLeft,
        AddRight,
        LeaveOut,
        Find,
        Replace,
        FindNext,
        FindPrevious,
        GoToLine,
        Save,
        CopyPatch,
        SavePatch,
        Undo,
        Redo,
        SideBySide,
        Unified,
        CollapseUnchanged,
        CompareWhitespace,
        TrimWhitespace,
        IgnoreWhitespace,
        IgnoreLineEndings,
        IgnoreCase,
        ShowWhitespace,
        WrapLines,
        ScrollTogether,
        MovedLines,
        Blame,
        TabWidth2,
        TabWidth4,
        TabWidth8,
        ApplyNonConflicting,
        RestoreTabs,
    ];

    /// What the command does, as the palette and the sheet show it.
    pub fn name(self) -> &'static str {
        match self {
            NewTab => "New tab",
            CloseTab => "Close tab",
            ReopenTab => "Reopen closed tab",
            NextTab => "Next tab",
            PreviousTab => "Previous tab",
            Shortcuts => "Keyboard shortcuts",
            Palette => "Command palette",
            ZoomIn => "Increase text size",
            ZoomOut => "Decrease text size",
            ZoomReset => "Reset text size",
            Theme => "Switch theme",
            Settings => "Settings",
            About => "About anydiff",
            SwapSides => "Swap sides",
            ChangeLeft => "Change left side",
            ChangeRight => "Change right side",
            History => "Show history",
            FilesPanel => "Toggle file list",
            NextFile => "Next file",
            PreviousFile => "Previous file",
            ShowFolders => "Show folder comparison",
            Refresh => "Refresh folder comparison",
            FilterFiles => "Filter files",
            FindInFiles => "Find in files",
            ExpandFolders => "Expand all folders",
            CollapseFolders => "Collapse all folders",
            NextChange => "Next change",
            PreviousChange => "Previous change",
            TakeLeft => "Accept left change",
            TakeRight => "Accept right change",
            AddLeft => "Append left change",
            AddRight => "Append right change",
            LeaveOut => "Ignore change (merge)",
            Find => "Find",
            Replace => "Replace",
            FindNext => "Next match",
            FindPrevious => "Previous match",
            GoToLine => "Go to line",
            Save => "Save",
            CopyPatch => "Copy as patch",
            SavePatch => "Save as patch",
            Undo => "Undo",
            Redo => "Redo",
            SideBySide => "Side-by-side view",
            Unified => "Unified view",
            CollapseUnchanged => "Toggle collapsed unchanged lines",
            CompareWhitespace => "Whitespace: compare all",
            TrimWhitespace => "Whitespace: ignore leading and trailing",
            IgnoreWhitespace => "Whitespace: ignore all",
            IgnoreLineEndings => "Toggle ignore line endings",
            IgnoreCase => "Toggle ignore case",
            ShowWhitespace => "Toggle visible whitespace",
            WrapLines => "Toggle line wrap",
            ScrollTogether => "Toggle synchronized scrolling",
            MovedLines => "Toggle moved line detection",
            Blame => "Toggle blame",
            TabWidth2 => "Tab width: 2",
            TabWidth4 => "Tab width: 4",
            TabWidth8 => "Tab width: 8",
            ApplyNonConflicting => "Apply non-conflicting changes (merge)",
            RestoreTabs => "Toggle reopening tabs on startup",
        }
    }

    /// The group of the command in the sheet.
    pub fn group(self) -> &'static str {
        match self {
            Palette | Shortcuts | ZoomIn | ZoomOut | ZoomReset | Theme | Settings | About => {
                "Window"
            }
            NewTab | CloseTab | ReopenTab | NextTab | PreviousTab | RestoreTabs => "Tabs",
            SwapSides | ChangeLeft | ChangeRight | History | CopyPatch | SavePatch => "Comparison",
            FilesPanel | NextFile | PreviousFile | ShowFolders | Refresh | FilterFiles
            | FindInFiles | ExpandFolders | CollapseFolders => "Folders",
            NextChange | PreviousChange | TakeLeft | TakeRight | AddLeft | AddRight | LeaveOut
            | Find | Replace | FindNext | FindPrevious | GoToLine | Save | Undo | Redo
            | ApplyNonConflicting => "Text",
            SideBySide | Unified | CollapseUnchanged | CompareWhitespace | TrimWhitespace
            | IgnoreWhitespace | IgnoreLineEndings | IgnoreCase | ShowWhitespace | WrapLines
            | ScrollTogether | MovedLines | Blame | TabWidth2 | TabWidth4 | TabWidth8 => "View",
        }
    }

    /// The keys that a Mac has in the place of the others.
    fn mac_keys(self) -> Option<&'static str> {
        Some(match self {
            NextTab => "Control+Tab",
            PreviousTab => "Control+Shift+Tab",
            Shortcuts => "Ctrl+/",
            Refresh => "Ctrl+R",
            NextChange => "Ctrl+Alt+Down",
            PreviousChange => "Ctrl+Alt+Up",
            TakeLeft => "Control+Ctrl+Right",
            TakeRight => "Control+Ctrl+Left",
            AddLeft => "Control+Ctrl+Shift+Right",
            AddRight => "Control+Ctrl+Shift+Left",
            LeaveOut => "Control+Ctrl+Delete",
            Replace => "Ctrl+Alt+F",
            FindNext => "Ctrl+G",
            FindPrevious => "Ctrl+Shift+G",
            GoToLine => "Ctrl+L",
            Redo => "Ctrl+Shift+Z",
            _ => return None,
        })
    }

    /// What a button of the command does, with the keys.
    pub fn hint(self, what: &str) -> String {
        match self.keys() {
            Some(keys) => format!("{what} ({keys})"),
            None => what.to_string(),
        }
    }

    /// The keys of the command, with Ctrl written as on the system, if it has keys.
    pub fn keys(self) -> Option<String> {
        if cfg!(target_os = "macos")
            && let Some(keys) = self.mac_keys()
        {
            return Some(system_keys(keys));
        }
        let keys = match self {
            NewTab => "Ctrl+T",
            CloseTab => "Ctrl+W",
            ReopenTab => "Ctrl+Shift+T",
            NextTab => "Ctrl+Tab",
            PreviousTab => "Ctrl+Shift+Tab",
            Shortcuts => "F1",
            Palette => "Ctrl+Shift+P",
            ZoomIn => "Ctrl+Plus",
            ZoomOut => "Ctrl+Minus",
            ZoomReset => "Ctrl+0",
            Settings => "Ctrl+,",
            FilesPanel => "Ctrl+B",
            NextFile => "Alt+Down",
            PreviousFile => "Alt+Up",
            Refresh => "F5",
            FilterFiles => "Ctrl+F",
            FindInFiles => "Ctrl+Shift+F",
            NextChange => "F7",
            PreviousChange => "Shift+F7",
            TakeLeft => "Alt+Right",
            TakeRight => "Alt+Left",
            AddLeft => "Alt+Shift+Right",
            AddRight => "Alt+Shift+Left",
            LeaveOut => "Alt+Delete",
            Find => "Ctrl+F",
            Replace => "Ctrl+H",
            FindNext => "F3",
            FindPrevious => "Shift+F3",
            GoToLine => "Ctrl+G",
            Save => "Ctrl+S",
            Undo => "Ctrl+Z",
            Redo => "Ctrl+Y",
            _ => return None,
        };
        Some(system_keys(keys))
    }

    /// True if the command can run in `context`.
    pub fn available(self, c: &Context) -> bool {
        let free = !c.merge_tool;
        let group = c.folders || c.conflicts;
        match self {
            Palette | Shortcuts | ZoomIn | ZoomOut | ZoomReset | Theme | Settings | About => true,
            NewTab | RestoreTabs => free,
            CloseTab => free,
            ReopenTab => free && c.closed_tabs,
            NextTab | PreviousTab => free && c.tabs,
            SwapSides => free && c.sides && !c.merge,
            ChangeLeft | ChangeRight => free && c.sides && !c.merge,
            History => free && c.history,
            FilesPanel | NextFile | PreviousFile => group && c.file,
            ShowFolders => c.folders && c.file,
            Refresh => group && !c.file,
            ExpandFolders | CollapseFolders => c.folders && !c.file,
            FilterFiles => c.folders && !c.file,
            FindInFiles => c.folders,
            NextChange | PreviousChange | TakeLeft | TakeRight | AddLeft | AddRight | Find
            | Replace | FindNext | FindPrevious | GoToLine | Save | Undo | Redo
            | ShowWhitespace | WrapLines | ScrollTogether | TabWidth2 | TabWidth4 | TabWidth8 => {
                c.file && c.text
            }
            SideBySide | Unified | CollapseUnchanged | CompareWhitespace | TrimWhitespace
            | IgnoreWhitespace | IgnoreLineEndings | IgnoreCase | MovedLines | CopyPatch
            | SavePatch => c.file && c.text && !c.merge,
            Blame => c.file && c.text && !c.merge && c.sides,
            ApplyNonConflicting | LeaveOut => c.merge,
        }
    }

    /// True if `query` finds the command: every word of it is in its name or its keys.
    pub fn matches(self, query: &str) -> bool {
        let name = self.name().to_lowercase();
        let keys = self.keys().unwrap_or_default().to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| name.contains(word) || keys.contains(word))
    }
}

/// Keys that work in the text but are not commands, for the sheet.
pub const TEXT_KEYS: [(&str, &str); 10] = if cfg!(target_os = "macos") {
    MAC_TEXT_KEYS
} else {
    OTHER_TEXT_KEYS
};

const MAC_TEXT_KEYS: [(&str, &str); 10] = {
    let mut keys = OTHER_TEXT_KEYS;
    keys[3].0 = "Ctrl+Left, Ctrl+Right";
    keys[4].0 = "Ctrl+Up, Ctrl+Down";
    keys[6].0 = "Alt+Left, Alt+Right";
    keys
};

const OTHER_TEXT_KEYS: [(&str, &str); 10] = [
    ("Ctrl+C, Ctrl+X, Ctrl+V", "Copy, cut, paste"),
    ("Ctrl+A", "Select all"),
    ("Tab, Shift+Tab", "Indent, unindent"),
    ("Home, End", "Line start, line end"),
    ("Ctrl+Home, Ctrl+End", "Document start, document end"),
    ("Page Up, Page Down", "Page up, page down"),
    ("Ctrl+Left, Ctrl+Right", "Previous word, next word"),
    ("Double, triple click", "Select word, line"),
    ("Ctrl+click on >> or <<", "Append the change"),
    ("Right click", "Context menu"),
];

/// Keys written with Ctrl as the system names it: ⌘ on macOS.
pub fn system_keys(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        mac_symbols(keys)
    } else {
        keys.to_string()
    }
}

/// The symbols of the keys in the order of the menus of macOS. Control is the Ctrl key of a Mac.
fn mac_symbols(keys: &str) -> String {
    [
        ("Control+Shift+", "⌃⇧"),
        ("Control+", "⌃"),
        ("Ctrl+Alt+", "⌥⌘"),
        ("Ctrl+Shift+", "⇧⌘"),
        ("Ctrl+", "⌘"),
        ("Alt+", "⌥"),
        ("Shift+", "⇧"),
    ]
    .iter()
    .fold(keys.to_string(), |keys, (name, symbol)| {
        keys.replace(name, symbol)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_is_listed_once() {
        let listed = Command::ALL;
        for (i, command) in listed.iter().enumerate() {
            assert!(!listed[i + 1..].contains(command), "{command:?}");
        }
    }

    #[test]
    fn keys_of_a_mac() {
        assert_eq!(mac_symbols("Ctrl+Shift+T"), "⇧⌘T");
        assert_eq!(mac_symbols("Control+Shift+Tab"), "⌃⇧Tab");
        assert_eq!(mac_symbols("Alt+Left, Alt+Right"), "⌥Left, ⌥Right");
        assert_eq!(MAC_TEXT_KEYS[6].1, "Previous word, next word");
    }

    #[test]
    fn words_find_commands() {
        assert!(NextChange.matches("next ch"));
        assert!(NextChange.matches(&NextChange.keys().unwrap()));
        assert!(!NextChange.matches("previous"));
        assert!(TabWidth8.matches("tab 8"));
        assert!(Save.matches(""));
    }

    #[test]
    fn availability() {
        let file = Context {
            file: true,
            text: true,
            sides: true,
            ..Context::default()
        };
        assert!(NextChange.available(&file));
        assert!(!NextFile.available(&file));
        assert!(!Refresh.available(&file));
        let merge_tool = Context {
            merge: true,
            merge_tool: true,
            ..file
        };
        assert!(!NewTab.available(&merge_tool));
        assert!(!SwapSides.available(&merge_tool));
        assert!(ApplyNonConflicting.available(&merge_tool));
        assert!(!IgnoreCase.available(&merge_tool));
    }
}
