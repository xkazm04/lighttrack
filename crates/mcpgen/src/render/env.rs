//! The environment a rendered server reads, whatever its language: the base-URL override and one
//! variable per security scheme (names only; values are read at call time).

use crate::inventory::AuthScheme;
use crate::plan::Plan;

use super::env_stem;

pub(crate) struct Env {
    pub(crate) base_url_env: String,
    pub(crate) base_url: String,
    pub(crate) auth: Vec<AuthScheme>,
}

impl Env {
    pub(crate) fn of(plan: &Plan) -> Result<Env, String> {
        let s = &plan.server;
        for a in &s.auth {
            let ok =
                !a.env.is_empty() && a.env.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !ok {
                return Err(format!(
                    "security scheme `{}` names environment variable `{}`; use letters, digits and _",
                    a.id, a.env
                ));
            }
        }
        Ok(Env {
            base_url_env: format!("{}_BASE_URL", env_stem(&s.prefix)),
            base_url: s.base_url.clone().unwrap_or_default(),
            auth: s.auth.clone(),
        })
    }

    pub(crate) fn scheme(&self, id: &str) -> Option<&AuthScheme> {
        self.auth.iter().find(|a| a.id == id)
    }
}
