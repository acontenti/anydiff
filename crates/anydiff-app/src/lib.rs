mod app;
mod colors;
mod editor;
mod file_view;
mod folder_view;
mod highlight;
pub mod layout;
mod pane;
mod start;
mod text;
mod theme;
mod window;

pub use app::{App, FolderInput, Loaded, MergeInput, run, run_merge};
pub use file_view::{FileView, ViewMode};
pub use folder_view::{Filters, FolderView};
pub use layout::Side;
pub use pane::FileInput;
pub use start::{Recents, StartScreen};
