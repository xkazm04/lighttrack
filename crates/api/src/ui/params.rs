//! The page's whole state lives in its URL: which benchmark, which run is drilled into, the sort,
//! the case filter. Every link the page renders is built here, so a reload, a shared link and the
//! no-JavaScript path all land on the same view.

use serde::Deserialize;

use super::drill::Filter;
use super::fmt::enc;
use super::model::{Sort, SortKey};
use super::overview::Pick;

#[derive(Deserialize, Default, Clone, Debug)]
pub(crate) struct Params {
    pub(crate) project: Option<String>,
    pub(crate) benchmark: Option<String>,
    pub(crate) run: Option<String>,
    pub(crate) sort: Option<String>,
    pub(crate) dir: Option<String>,
    pub(crate) filter: Option<String>,
    /// One case opened inline (its body rendered server-side, not fetched on toggle).
    pub(crate) case: Option<u32>,
    /// The diff's baseline (older) and compared (newer) run ids.
    pub(crate) a: Option<String>,
    pub(crate) b: Option<String>,
    /// The Judge page's key: which judge, on which rubric, on which dimension.
    pub(crate) judge: Option<String>,
    pub(crate) rubric_id: Option<String>,
    pub(crate) dimension: Option<String>,
    /// The Tools page's production window: `24h`, `7d` (default), `30d` or `all`.
    pub(crate) window: Option<String>,
}

fn some(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|s| !s.is_empty())
}

impl Params {
    pub(crate) fn pick(&self) -> Pick {
        Pick {
            project: some(&self.project).map(str::to_string),
            benchmark: some(&self.benchmark).map(str::to_string),
        }
    }

    pub(crate) fn run(&self) -> Option<&str> {
        some(&self.run)
    }

    pub(crate) fn sort(&self) -> Sort {
        let Some(key) = some(&self.sort).and_then(SortKey::parse) else {
            return Sort::default();
        };
        let desc = match some(&self.dir) {
            Some("asc") => false,
            Some("desc") => true,
            _ => key.natural_desc(),
        };
        Sort { key, desc }
    }

    pub(crate) fn filter(&self) -> Filter {
        Filter::parse(some(&self.filter))
    }

    pub(crate) fn a(&self) -> Option<&str> {
        some(&self.a)
    }

    pub(crate) fn b(&self) -> Option<&str> {
        some(&self.b)
    }

    pub(crate) fn judge(&self) -> Option<&str> {
        some(&self.judge)
    }

    pub(crate) fn rubric_id(&self) -> Option<&str> {
        some(&self.rubric_id)
    }

    pub(crate) fn dimension(&self) -> Option<&str> {
        some(&self.dimension)
    }

    pub(crate) fn window(&self) -> Option<&str> {
        some(&self.window)
    }

    pub(crate) fn href(&self) -> String {
        self.href_at("/ui/")
    }

    /// The same state on another page: `/ui/runs`, `/ui/diff`, `/ui/judge`, `/ui/tools`.
    pub(crate) fn href_at(&self, path: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut push = |k: &str, v: &Option<String>| {
            if let Some(v) = some(v) {
                parts.push(format!("{k}={}", enc(v)));
            }
        };
        push("project", &self.project);
        push("benchmark", &self.benchmark);
        push("run", &self.run);
        push("sort", &self.sort);
        push("dir", &self.dir);
        push("filter", &self.filter);
        push("a", &self.a);
        push("b", &self.b);
        push("judge", &self.judge);
        push("rubric_id", &self.rubric_id);
        push("dimension", &self.dimension);
        push("window", &self.window);
        if let Some(c) = self.case {
            parts.push(format!("case={c}"));
        }
        if parts.is_empty() {
            path.to_string()
        } else {
            format!("{path}?{}", parts.join("&"))
        }
    }

    /// Two runs of one benchmark, compared: `a` the baseline, `b` the run read against it.
    pub(crate) fn for_diff(project: &str, bench: &str, a: &str, b: &str) -> Params {
        Params {
            a: Some(a.to_string()),
            b: Some(b.to_string()),
            ..Params::for_bench(project, bench)
        }
    }

    /// A different benchmark: nothing about the old one's view carries over.
    pub(crate) fn for_bench(project: &str, bench: &str) -> Params {
        Params {
            project: Some(project.to_string()),
            benchmark: Some(bench.to_string()),
            ..Default::default()
        }
    }

    /// The same benchmark, pinned by id so the link survives another benchmark becoming newer.
    pub(crate) fn pinned(&self, project: &str, bench: &str) -> Params {
        Params {
            project: Some(project.to_string()),
            benchmark: Some(bench.to_string()),
            ..self.clone()
        }
    }

    pub(crate) fn with_run(&self, run: Option<&str>) -> Params {
        Params {
            run: run.map(str::to_string),
            filter: None,
            case: None,
            ..self.clone()
        }
    }

    pub(crate) fn with_filter(&self, f: Filter) -> Params {
        Params {
            filter: (f != Filter::All).then(|| f.as_param().to_string()),
            case: None,
            ..self.clone()
        }
    }

    pub(crate) fn with_case(&self, case: Option<u32>) -> Params {
        Params {
            case,
            ..self.clone()
        }
    }

    /// The link a column header points at: first click sorts best-first, a second flips it.
    pub(crate) fn with_sort(&self, key: &SortKey, current: &Sort) -> Params {
        let desc = if &current.key == key {
            !current.desc
        } else {
            key.natural_desc()
        };
        Params {
            sort: Some(key.as_param()),
            dir: Some(if desc { "desc" } else { "asc" }.to_string()),
            ..self.clone()
        }
    }
}
