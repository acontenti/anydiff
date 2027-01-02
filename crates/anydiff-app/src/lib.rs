mod about;
#[cfg(windows)]
mod alt_codes;
mod app;
pub mod binary_view;
mod blame_column;
mod colors;
pub mod commands;
pub mod conflicts;
mod editor;
#[cfg(windows)]
pub mod explorer;
mod external;
mod file_view;
mod find;
mod folder_view;
mod highlight;
pub mod history_panel;
pub mod instance;
pub mod layout;
pub mod line_counts;
mod mac_keys;
#[cfg(target_os = "macos")]
mod menu;
mod merge_file;
mod notice;
mod pair_work;
mod palette;
mod pane;
pub mod point_picker;
#[cfg(target_os = "macos")]
mod quit;
mod ref_names;
mod search_panel;
mod settings;
mod settings_window;
mod start;
#[cfg(target_os = "macos")]
mod system_buttons;
mod tabs;
mod text;
mod text_font;
mod theme;
mod toolbar;
mod tools;
mod window;

pub use app::{FolderInput, Loaded, MergeInput};
pub use file_view::{Collapse, Display, FileView, ViewMode};
pub use folder_view::{Filters, FolderView};
pub use instance::Open;
pub use layout::Side;
pub use pane::FileInput;
pub use settings::Settings;
pub use start::{Recents, StartScreen};
pub use tabs::{App, run, run_merge};
