//! The install log: everything `provision` prints, and everything the commands
//! it runs print, shown as usual and kept in [`LOG`] as well. `provision` keeps
//! it itself, so it doesn't depend on a front-end capturing it, and saves it
//! when the install ends: onto the installed system, and onto every writable
//! USB stick (docs/installer-plan.md, D10).
//!
//! It works by pointing the process's stdout and stderr at a pipe: the
//! commands `provision` runs inherit them, so their output lands in the log
//! too. A thread copies the pipe to the original stdout and the file.

use anyhow::{Context, Result};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Where the log is kept while installing.
pub const LOG: &str = "/run/manifest-os/install.log";

/// Start keeping the log in `path`. Call once, before anything is printed.
pub fn start(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("opening the log {}", path.display()))?;
    let _ = std::io::stdout().flush();
    let (read_end, screen) = unsafe {
        let mut fds = [0; 2];
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error()).context("making the log's pipe");
        }
        // Keep the real stdout for the screen, then send stdout and stderr
        // into the pipe. The read end isn't inherited by the commands run.
        let screen = libc::dup(1);
        libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(screen, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::dup2(fds[1], 1);
        libc::dup2(fds[1], 2);
        libc::close(fds[1]);
        (File::from_raw_fd(fds[0]), File::from_raw_fd(screen))
    };
    std::thread::spawn(move || {
        let (mut read_end, mut screen) = (read_end, screen);
        let mut buf = [0u8; 8192];
        while let Ok(n) = read_end.read(&mut buf) {
            if n == 0 {
                break;
            }
            let _ = screen.write_all(&buf[..n]);
            let _ = file.write_all(&buf[..n]);
            let _ = file.flush();
        }
    });
    Ok(())
}

/// Let the log catch up with what's been printed, before it's copied.
pub fn settle() {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::thread::sleep(std::time::Duration::from_millis(300));
}
