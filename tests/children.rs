//! The children of metator's tests end with the test, however it ends: an
//! abort or a SIGKILL runs no `Drop`, and a limen, a private dbus-daemon or
//! a client left so ran on with parent 1.

use std::process::Command;

/// Has the child killed when the test process ends. (Strictly, the signal
/// comes when the thread that started the child ends: a test starts its
/// children on its own thread.)
pub fn die_with_test(command: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    let test = std::process::id();
    // SAFETY: prctl, getppid and _exit are async-signal-safe; nothing is allocated.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The test ended before the signal was asked for.
            if libc::getppid() as u32 != test {
                libc::_exit(1);
            }
            Ok(())
        })
    }
}
