//! Only an install's work on the disk, for scripts/vm-test/disks.sh: check the
//! plan, lay the disk out, and leave it mounted at /mnt. As destructive as an
//! install, so it runs nowhere but in that VM.
//!
//!     disk-stage PLAN.json [undo]
//!
//! With `undo` it then does what an install that fails does.

use anyhow::{bail, Context, Result};
use manifest::exec::Ctx;
use manifest_os::{alongside, installer, live, plan::InstallPlan, storage};

fn main() -> Result<()> {
    if !std::path::Path::new("/run/archiso").exists() {
        bail!("this isn't the live system");
    }
    let path = std::env::args().nth(1).context("which plan?")?;
    let plan: InstallPlan = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let (ctx, uefi) = (Ctx::new(false), installer::is_uefi());
    let disk = live::check_install_disk(&plan.disk, &live::all_disks()?)?;
    if let Some(problem) = plan.layout_problem(Some(&disk), uefi) {
        bail!("refused: {problem}");
    }
    if let Some(beside) = &plan.alongside {
        alongside::check(&disk, beside, &ctx)?;
    }
    let before = alongside::Table::read(&plan.disk);
    storage::prepare(&plan.disk, &plan.storage, plan.alongside.as_ref(), uefi, manifest::base::Base::Arch, &ctx)?;
    if std::env::args().nth(2).as_deref() == Some("undo") {
        storage::release(&plan.disk, &ctx);
        alongside::undo(&plan.disk, &before?, &ctx)?;
    }
    Ok(())
}
