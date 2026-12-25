//! Process-group helpers so SIGINT/SIGTERM reap ffmpeg/capture child trees.

use std::sync::atomic::{AtomicBool, Ordering};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

pub fn shutdown_requested() -> bool {
    SHUTDOWN.load(Ordering::SeqCst)
}

/// Put this process in its own group so we can kill descendants without
/// signalling the MCP client that spawned us.
pub fn become_group_leader() {
    #[cfg(unix)]
    unsafe {
        let _ = libc::setpgid(0, 0);
    }
}

/// On SIGINT/SIGTERM, kill every other process in our group, then exit.
pub fn install_mcp_signal_handlers() {
    #[cfg(unix)]
    {
        tokio::spawn(async {
            let mut sigterm = match tokio::signal::unix::signal(
                tokio::signal::unix::SignalKind::terminate(),
            ) {
                Ok(s) => s,
                Err(_) => return,
            };
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
            SHUTDOWN.store(true, Ordering::SeqCst);
            kill_child_tree();
            std::process::exit(1);
        });
    }
    #[cfg(not(unix))]
    {
        tokio::spawn(async {
            let _ = tokio::signal::ctrl_c().await;
            SHUTDOWN.store(true, Ordering::SeqCst);
            std::process::exit(1);
        });
    }
}

/// Kill every process in our process group except ourselves.
pub fn kill_child_tree() {
    #[cfg(unix)]
    unsafe {
        let me = libc::getpid();
        let pgid = libc::getpgrp();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let pid: libc::pid_t = match entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.parse().ok())
                {
                    Some(pid) if pid != me => pid,
                    _ => continue,
                };
                if libc::getpgid(pid) == pgid {
                    let _ = libc::kill(pid, libc::SIGTERM);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
            if let Ok(entries) = std::fs::read_dir("/proc") {
                for entry in entries.flatten() {
                    let pid: libc::pid_t = match entry
                        .file_name()
                        .to_str()
                        .and_then(|s| s.parse().ok())
                    {
                        Some(pid) if pid != me => pid,
                        _ => continue,
                    };
                    if libc::getpgid(pid) == pgid {
                        let _ = libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
        } else if pgid == me {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
            let _ = libc::kill(-pgid, libc::SIGTERM);
            std::thread::sleep(std::time::Duration::from_millis(40));
            let _ = libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_flag_starts_clear() {
        assert!(!shutdown_requested());
    }
}
