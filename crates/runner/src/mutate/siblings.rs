//! Which other tool a model would most plausibly call: the most similar one by word overlap of its
//! name, title and description, the confusion a vague description invites.

use std::collections::BTreeSet;

use lighttrack_core::{BenchmarkCase, ToolCatalog};

use super::{subject, Subject};

/// The tool names mutants may swap in, with the text their similarity is measured over.
pub(crate) struct Siblings {
    tools: Vec<(String, BTreeSet<String>)>,
}

pub(super) fn words(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(str::to_lowercase)
        .collect()
}

fn name_words(name: &str) -> BTreeSet<String> {
    words(&name.replace(['_', '-', '.'], " "))
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let union = a.union(b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(b).count() as f64 / union as f64
}

impl Siblings {
    /// From the catalog when there is one (name + title + description); else from every tool name
    /// the spec's cases expect.
    pub(crate) fn new(cat: Option<&ToolCatalog>, cases: &[BenchmarkCase]) -> Siblings {
        let tools = match cat {
            Some(c) => c
                .tools
                .iter()
                .map(|t| {
                    let mut w = name_words(&t.name);
                    w.extend(words(t.title.as_deref().unwrap_or("")));
                    w.extend(words(&t.description));
                    (t.name.clone(), w)
                })
                .collect(),
            None => {
                let mut names = BTreeSet::new();
                for c in cases {
                    if let Subject::Tools(e) = subject(c.expected.as_deref()) {
                        names.extend(e.calls.into_iter().map(|c| c.name));
                    }
                }
                names
                    .into_iter()
                    .map(|n| {
                        let w = name_words(&n);
                        (n, w)
                    })
                    .collect()
            }
        };
        Siblings { tools }
    }

    fn text_of(&self, name: &str) -> BTreeSet<String> {
        self.tools
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, w)| w.clone())
            .unwrap_or_else(|| name_words(name))
    }

    /// The tool most similar to `text` that is not in `avoid` (ties: the first in catalog order).
    pub(crate) fn closest(&self, text: &BTreeSet<String>, avoid: &[&str]) -> Option<String> {
        let mut best: Option<(&str, f64)> = None;
        for (n, w) in &self.tools {
            if avoid.contains(&n.as_str()) {
                continue;
            }
            let s = jaccard(text, w);
            if best.is_none_or(|(_, b)| s > b) {
                best = Some((n, s));
            }
        }
        best.map(|(n, _)| n.to_string())
    }

    /// The most similar other tool to `name`.
    pub(crate) fn sibling(&self, name: &str, avoid: &[&str]) -> Option<String> {
        let mut skip = avoid.to_vec();
        skip.push(name);
        self.closest(&self.text_of(name), &skip)
    }
}
