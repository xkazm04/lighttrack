//! How a trace-judging cycle is asked to choose what it judges, as the CLI flags and the
//! `score_traces` job payload both spell it.

/// Share of the budget spent on the random slice when the caller does not say.
pub const DEFAULT_RANDOM_SHARE: f64 = 0.2;

/// The model that looks at every trace before the judge reads any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screener {
    /// Its `[provider/]model[@effort]` spec.
    pub model: String,
}

impl Screener {
    /// `model:<judge spec>`. `rules` was accepted in v0.0.14 and may still be in a stored schedule, so
    /// it is refused by name.
    pub fn parse(s: &str) -> Result<Screener, String> {
        match s.split_once(':') {
            Some(("model", spec)) if !spec.trim().is_empty() => Ok(Screener {
                model: spec.trim().to_string(),
            }),
            None if s == "rules" => Err(
                "'screen': 'rules' was removed, because it found failures no better than picking at \
                 random. Use 'model:<judge spec>', or 'sample_every' for a free random sample"
                    .into(),
            ),
            _ => Err(format!("'screen' must be 'model:<judge spec>', got {s:?}")),
        }
    }

    /// What a [`crate::TraceScreen::screener`] says. The suffix moves when the prompt does.
    pub fn id(&self) -> String {
        format!("model:{}/1", self.model)
    }
}

/// Refuse a combination that would not do what it says: a budget with nothing to spend it by.
pub fn check_screening(
    screen: Option<&str>,
    budget: Option<usize>,
    random_share: Option<f64>,
) -> Result<Option<Screener>, String> {
    if let Some(share) = random_share {
        if !(0.0..=1.0).contains(&share) {
            return Err(format!(
                "'random_share' must be between 0 and 1, got {share}"
            ));
        }
    }
    match screen {
        Some(s) => Screener::parse(s).map(Some),
        None if budget.is_some() => Err(
            "'budget' needs 'screen': without one nothing says which traces to spend it on".into(),
        ),
        None if random_share.is_some() => {
            Err("'random_share' needs 'screen': it is a share of the screened budget".into())
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screener_is_a_named_model() {
        let removed = Screener::parse("rules").unwrap_err();
        assert!(removed.contains("was removed"), "{removed}");
        assert_eq!(
            Screener::parse("model:openai/gpt-x@low").map(|s| s.id()),
            Ok("model:openai/gpt-x@low/1".into())
        );
        for bad in ["", "rule", "model", "model:", "model: ", "rules:x", "haiku"] {
            assert!(Screener::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_budget_or_a_share_without_a_screen_is_refused() {
        assert_eq!(check_screening(None, None, None), Ok(None));
        assert!(check_screening(None, Some(5), None).is_err());
        assert!(check_screening(None, None, Some(0.5)).is_err());
        assert!(check_screening(Some("model:m"), Some(0), Some(1.0)).is_ok());
        for share in [-0.1, 1.1, f64::NAN] {
            assert!(check_screening(Some("model:m"), None, Some(share)).is_err());
        }
    }
}
