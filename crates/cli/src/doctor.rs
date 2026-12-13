//! `lt doctor` — stub; implemented by its work package.

use anyhow::Result;

use crate::cli::{Cli, DoctorArgs};

pub(crate) fn run(_cli: &Cli, _args: &DoctorArgs) -> Result<()> {
    anyhow::bail!("`lt doctor` is not implemented yet")
}
