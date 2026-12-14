//! Working out new names for many files at once, before anything is touched.

use crate::valid_name;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rule {
    /// A new name for every file, numbered. `#` marks where the number goes, and
    /// `##` pads it to two digits. Empty keeps each file's own name.
    pub pattern: String,
    pub find: String,
    pub replace: String,
    pub prefix: String,
    pub suffix: String,
    pub case: Case,
    pub start: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    Title,
}

/// The name and the extension with its dot. Folders have no extension.
fn split(name: &str, is_dir: bool) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && !is_dir => name.split_at(dot),
        _ => (name, ""),
    }
}

fn title(text: &str) -> String {
    let mut start = true;
    text.chars()
        .map(|c| {
            let out = if start {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c.to_lowercase().next().unwrap_or(c)
            };
            start = !c.is_alphanumeric() && c != '\'';
            out
        })
        .collect()
}

fn numbered(pattern: &str, number: u32) -> String {
    let Some(at) = pattern.find('#') else {
        return format!("{pattern} ({number})");
    };
    let width = pattern[at..].chars().take_while(|&c| c == '#').count();
    format!(
        "{}{number:0width$}{}",
        &pattern[..at],
        &pattern[at + width..]
    )
}

/// What `name` becomes. `index` counts from zero through the selection. The
/// extension is never changed.
pub fn apply(rule: &Rule, name: &str, is_dir: bool, index: usize) -> String {
    let (stem, extension) = split(name, is_dir);
    let mut stem = if rule.pattern.is_empty() {
        stem.to_owned()
    } else {
        numbered(&rule.pattern, rule.start.saturating_add(index as u32))
    };
    if !rule.find.is_empty() {
        stem = stem.replace(&rule.find, &rule.replace);
    }
    stem = match rule.case {
        Case::Keep => stem,
        Case::Lower => stem.to_lowercase(),
        Case::Upper => stem.to_uppercase(),
        Case::Title => title(&stem),
    };
    format!("{}{stem}{}{extension}", rule.prefix, rule.suffix)
}

#[derive(Debug, PartialEq)]
pub struct Planned {
    pub from: String,
    pub to: String,
    /// Why it can't be done.
    pub problem: Option<&'static str>,
}

/// The new name of each chosen item. `others` are names in the folder that are
/// not being renamed.
pub fn plan(rule: &Rule, chosen: &[(String, bool)], others: &[String]) -> Vec<Planned> {
    let mut taken: Vec<String> = others.iter().map(|n| n.to_lowercase()).collect();
    let current: Vec<String> = chosen.iter().map(|c| c.0.to_lowercase()).collect();
    chosen
        .iter()
        .enumerate()
        .map(|(index, (from, is_dir))| {
            let to = apply(rule, from, *is_dir, index);
            let key = to.to_lowercase();
            let problem = if !valid_name(&to) || to.trim() != to {
                Some("not a valid name")
            } else if taken.contains(&key) {
                Some("already taken")
            } else if key != from.to_lowercase() && current.contains(&key) {
                // Swapping names would need a temporary step, so it is refused.
                Some("another selected file has this name")
            } else {
                None
            };
            taken.push(key);
            Planned {
                from: from.clone(),
                to,
                problem,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<(String, bool)> {
        names.iter().map(|n| ((*n).to_owned(), false)).collect()
    }

    #[test]
    fn numbers_replaces_and_changes_case_but_keeps_extensions() {
        let rule = Rule {
            pattern: "trip ##".into(),
            start: 1,
            case: Case::Title,
            ..Rule::default()
        };
        assert_eq!(apply(&rule, "IMG_1.JPG", false, 0), "Trip 01.JPG");
        assert_eq!(apply(&rule, "IMG_2.JPG", false, 9), "Trip 10.JPG");
        let rule = Rule {
            find: "draft".into(),
            replace: "final".into(),
            prefix: "x-".into(),
            suffix: "-y".into(),
            ..Rule::default()
        };
        assert_eq!(apply(&rule, "draft.v2.txt", false, 0), "x-final.v2-y.txt");
        assert_eq!(apply(&rule, "a.folder", true, 0), "x-a.folder-y");
    }

    #[test]
    fn refuses_clashes_and_bad_names() {
        let rule = Rule {
            pattern: "same".into(),
            start: 1,
            ..Rule::default()
        };
        let planned = plan(&rule, &files(&["a.txt", "b.txt"]), &["same (2).txt".into()]);
        assert_eq!(planned[0].problem, None);
        assert_eq!(planned[1].problem, Some("already taken"));
        let rule = Rule {
            find: "a".into(),
            replace: "?".into(),
            ..Rule::default()
        };
        assert!(plan(&rule, &files(&["a"]), &[])[0].problem.is_some());
        let rule = Rule {
            case: Case::Upper,
            ..Rule::default()
        };
        assert_eq!(
            plan(&rule, &files(&["a.txt"]), &[])[0].problem,
            None,
            "case only"
        );
    }
}
