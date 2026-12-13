//! `lt init` — stub; implemented by its work package.

use anyhow::Result;

use crate::cli::{Cli, InitArgs};

pub(crate) fn run(_cli: &Cli, _args: &InitArgs) -> Result<()> {
    anyhow::bail!("`lt init` is not implemented yet")
}
