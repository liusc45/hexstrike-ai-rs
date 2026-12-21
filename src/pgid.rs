use std::io;

/// Sends a POSIX signal to the process group identified by `pid`.
pub fn signal_group(pid: u32, signal: libc::c_int) -> io::Result<()> {
    let Ok(pgid) = i32::try_from(pid) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "process group id out of range",
        ));
    };
    if pgid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a signalable process group",
        ));
    }
    // SAFETY: `pgid` is verified to be strictly positive (never 0 or -1, which
    // would target the caller's group or every permitted process). `libc::killpg`
    // is a thread-safe POSIX syscall that takes plain integer arguments and
    // does not read or write Rust memory.
    if unsafe { libc::killpg(pgid, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
