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
    pub const ALL: [Command; 57] = [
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
        TabWidth2,
        TabWidth4,
        TabWidth8,
        ApplyNonConflicting,
        RestoreTabs,
    ];

    /// What the command does, as the palette and the sheet show it.
    pub fn name(self) -> &'static str {
        match self {
            NewTab => "New comparison in a new tab",
            CloseTab => "Close the tab",
            ReopenTab => "Open the closed tab again",
            NextTab => "Next tab",
            PreviousTab => "Previous tab",
            Shortcuts => "Keyboard shortcuts",
            Palette => "Find a command",
            ZoomIn => "Larger text",
            ZoomOut => "Smaller text",
            ZoomReset => "Normal size of the text",
            Theme => "Next theme: system, light, dark",
            Settings => "Settings",
            About => "About anydiff",
            SwapSides => "Swap the left and right sides",
            ChangeLeft => "Compare another file or folder as the left side",
            ChangeRight => "Compare another file or folder as the right side",
            History => "History of the right file or folder",
            FilesPanel => "Show or hide the list of files",
            NextFile => "Next file of the folders",
            PreviousFile => "Previous file of the folders",
            ShowFolders => "Show the folders",
            Refresh => "Compare the folders again",
            FilterFiles => "Filter the files by name",
            ExpandFolders => "Expand all folders",
            CollapseFolders => "Collapse all folders",
            NextChange => "Next change",
            PreviousChange => "Previous change",
            TakeLeft => "Take the left lines of the change, and go to the next",
            TakeRight => "Take the right lines of the change, and go to the next",
            AddLeft => "Add the left lines of the change after the others",
            AddRight => "Add the right lines of the change after the others",
            LeaveOut => "Leave the change out, and go to the next (merge)",
            Find => "Find in the text",
            FindNext => "Next match",
            FindPrevious => "Previous match",
            GoToLine => "Go to a line",
            Save => "Save",
            CopyPatch => "Copy the differences as a patch",
            SavePatch => "Save the differences as a patch",
            Undo => "Undo",
            Redo => "Redo",
            SideBySide => "Side by side view",
            Unified => "Unified view",
            CollapseUnchanged => "Hide unchanged lines away from changes (unified view)",
            CompareWhitespace => "Whitespace: compare it all",
            TrimWhitespace => "Whitespace: ignore it at the start and end of lines",
            IgnoreWhitespace => "Whitespace: ignore it inside lines",
            IgnoreLineEndings => "Ignore line endings, or compare them",
            IgnoreCase => "Ignore letter case, or compare it",
            ShowWhitespace => "Show spaces and tabs, or hide them",
            WrapLines => "Wrap long lines, or not",
            ScrollTogether => "Scroll the sides together, or apart",
            TabWidth2 => "Tab width: 2 columns",
            TabWidth4 => "Tab width: 4 columns",
            TabWidth8 => "Tab width: 8 columns",
            ApplyNonConflicting => "Apply the changes that are not conflicts (merge)",
            RestoreTabs => "Open the tabs of the last session at start, or not",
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
            | ExpandFolders | CollapseFolders => "Folders",
            NextChange | PreviousChange | TakeLeft | TakeRight | AddLeft | AddRight | LeaveOut
            | Find | FindNext | FindPrevious | GoToLine | Save | Undo | Redo
            | ApplyNonConflicting => "Text",
            SideBySide | Unified | CollapseUnchanged | CompareWhitespace | TrimWhitespace
            | IgnoreWhitespace | IgnoreLineEndings | IgnoreCase | ShowWhitespace | WrapLines
            | ScrollTogether | TabWidth2 | TabWidth4 | TabWidth8 => "View",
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
            NextChange => "F7",
            PreviousChange => "Shift+F7",
            TakeLeft => "Alt+Right",
            TakeRight => "Alt+Left",
            AddLeft => "Alt+Shift+Right",
            AddRight => "Alt+Shift+Left",
            LeaveOut => "Alt+Delete",
            Find => "Ctrl+F",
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
        match self {
            Palette | Shortcuts | ZoomIn | ZoomOut | ZoomReset | Theme | Settings | About => true,
            NewTab | RestoreTabs => free,
            CloseTab => free,
            ReopenTab => free && c.closed_tabs,
            NextTab | PreviousTab => free && c.tabs,
            SwapSides => free && c.sides && !c.merge,
            ChangeLeft | ChangeRight => free && c.sides && !c.merge,
            History => free && c.history,
            FilesPanel | NextFile | PreviousFile | ShowFolders => c.folders && c.file,
            Refresh | ExpandFolders | CollapseFolders => c.folders && !c.file,
            FilterFiles => c.folders && !c.file,
            NextChange | PreviousChange | TakeLeft | TakeRight | AddLeft | AddRight | Find
            | FindNext | FindPrevious | GoToLine | Save | Undo | Redo | ShowWhitespace
            | WrapLines | ScrollTogether | TabWidth2 | TabWidth4 | TabWidth8 => c.file && c.text,
            SideBySide | Unified | CollapseUnchanged | CompareWhitespace | TrimWhitespace
            | IgnoreWhitespace | IgnoreLineEndings | IgnoreCase | CopyPatch | SavePatch => {
                c.file && c.text && !c.merge
            }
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
    ("Ctrl+A", "Select all the text of a side"),
    ("Tab, Shift+Tab", "Indent and unindent"),
    ("Home, End", "Start and end of the line"),
    ("Ctrl+Home, Ctrl+End", "Start and end of the text"),
    ("Page Up, Page Down", "A page up and down"),
    ("Ctrl+Left, Ctrl+Right", "A word left and right"),
    ("Double, triple click", "Select a word, a line"),
    (
        "Ctrl+click on >> or <<",
        "Add the lines after those of the other side",
    ),
    ("Right click", "Copy the selection or the lines of a change"),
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
        assert_eq!(MAC_TEXT_KEYS[6].1, "A word left and right");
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
