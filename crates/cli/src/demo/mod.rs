//! `lt demo` — stub; implemented by its work package.

use anyhow::Result;

use crate::cli::{Cli, DemoArgs};

pub(crate) fn run(_cli: &Cli, _args: &DemoArgs) -> Result<()> {
    anyhow::bail!("`lt demo` is not implemented yet")
}
