use std::collections::HashMap;

use anydiff_core::{ObjectId, RefKind, Reference, Repository};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Ui};

use crate::colors::Palette;

/// Most names shown next to a commit.
const SHOWN: usize = 4;

/// The names that the commits of a repository have: `HEAD`, branches and tags.
#[derive(Default)]
pub struct RefNames {
    head: Option<ObjectId>,
    /// Names of each commit, the branch of `HEAD` first, then branches, tags and remote branches.
    names: HashMap<ObjectId, Vec<(RefKind, String)>>,
}

impl RefNames {
    pub fn new(repo: &Repository, refs: &[Reference]) -> RefNames {
        let branch = repo.head_branch();
        let mut names: HashMap<ObjectId, Vec<(RefKind, String)>> = HashMap::new();
        for reference in refs {
            let of_commit = names.entry(reference.commit.id).or_default();
            of_commit.push((reference.kind, reference.name.clone()));
        }
        for of_commit in names.values_mut() {
            of_commit.sort_by_key(|(kind, name)| match kind {
                RefKind::Branch if Some(name) == branch.as_ref() => 0,
                RefKind::Branch => 1,
                RefKind::Tag => 2,
                RefKind::Remote => 3,
            });
        }
        RefNames {
            head: repo.head(),
            names,
        }
    }

    pub fn is_head(&self, id: ObjectId) -> bool {
        self.head == Some(id)
    }

    /// Adds the names of a commit to a line of text, each on its own background.
    pub fn append_to(&self, job: &mut LayoutJob, ui: &Ui, id: ObjectId) {
        if self.is_head(id) {
            append_head(job, ui);
        }
        let Some(names) = self.names.get(&id) else {
            return;
        };
        let visuals = ui.visuals();
        let (fill, color) = (visuals.widgets.inactive.bg_fill, visuals.text_color());
        for (kind, name) in names.iter().take(SHOWN) {
            append(job, ui, &format!("{} {name}", glyph(*kind)), fill, color);
        }
        if names.len() > SHOWN {
            append(job, ui, &format!("+{}", names.len() - SHOWN), fill, color);
        }
    }
}

pub fn glyph(kind: RefKind) -> &'static str {
    use egui_phosphor::regular as icon;
    match kind {
        RefKind::Branch => icon::GIT_BRANCH,
        RefKind::Remote => icon::CLOUD,
        RefKind::Tag => icon::TAG,
    }
}

/// Adds the mark of `HEAD` to a line of text.
pub fn append_head(job: &mut LayoutJob, ui: &Ui) {
    let fill = Palette::new(ui.visuals().dark_mode).current;
    append(
        job,
        ui,
        "HEAD",
        fill,
        crate::colors::readable(Color32::BLACK, fill),
    );
}

fn append(job: &mut LayoutJob, ui: &Ui, text: &str, background: Color32, color: Color32) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let format = TextFormat {
        background,
        ..TextFormat::simple(font.clone(), color)
    };
    job.append(&format!("\u{a0}{text}\u{a0}"), 0.0, format);
    job.append("  ", 0.0, TextFormat::simple(font, color));
}
