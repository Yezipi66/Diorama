//! Every prompt the owner can rewrite, across crates.
//!
//! The mechanism lives in [`dio_llm::template`]; each crate lists its own
//! rewritable prompts (`dio_llm::prompt::TEMPLATES`, and later this crate's
//! director, state and role prompts). This module is where the lists meet,
//! because it is the one crate that can see all of them, and it is what the
//! chat command and the settings page both read — so the page lists exactly
//! the prompts the chat will load.

pub use dio_llm::template;
pub use dio_llm::template::{Severity, Slot, TemplateIssue, TemplateSource, TemplateSpec};

/// Every rewritable prompt, in the order the settings page shows them.
pub fn all() -> Vec<&'static TemplateSpec> {
    dio_llm::prompt::TEMPLATES.to_vec()
}

/// The prompt with this id, if there is one.
pub fn find(id: &str) -> Option<&'static TemplateSpec> {
    all().into_iter().find(|spec| spec.id == id)
}

/// Load the owner's rewrites for the rest of this process, and say what is
/// wrong with any of them.
///
/// Returns one line per **high-severity** issue, ready to print as an
/// `@note`. Medium ones (a newer built-in, an empty file that fell back) wait
/// for the settings page: repeating them at every conversation start would
/// teach the owner to stop reading the line that matters.
///
/// No `HOME` and no `DIORAMA_PROMPT_DIR` → nothing is installed and every
/// prompt is the built-in.
pub fn install_from_default_dir() -> Vec<String> {
    let Some(dir) = template::default_dir() else {
        return Vec::new();
    };
    template::install(&dir, &all())
        .into_iter()
        .flat_map(|(spec, issues)| {
            issues
                .into_iter()
                .filter(|issue| issue.severity() == Severity::High)
                .map(move |issue| format!("提示词「{}」：{}", spec.title, issue.describe(spec)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        // The id is the rewrite's file name. Two prompts with one id would
        // read each other's rewrite.
        let mut ids: Vec<_> = all().iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all().len());
    }

    #[test]
    fn find_knows_every_listed_prompt() {
        for spec in all() {
            assert_eq!(find(spec.id).map(|s| s.id), Some(spec.id));
        }
        assert!(find("no_such_prompt").is_none());
    }
}
