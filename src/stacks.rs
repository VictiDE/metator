//! Every thread's stack, for the log when an update is stuck (the
//! watchdog's [`crate::watchdog::DUMP_AFTER`]): what holds the main thread
//! up, and what the threads it may wait for are doing.
//!
//! Each thread of the process is sent [`signal`] in turn. Its handler
//! records the thread's return addresses with glibc's `backtrace` into a
//! buffer set aside for that (it allocates nothing and takes no lock, as a
//! signal handler must not; `backtrace` is called once at [`install`] so
//! that it has loaded what it needs by then). The watchdog's thread then
//! names the addresses: metator's own from its symbol table
//! (`/proc/self/exe`, read for the dump and let go of after it), a
//! library's from its dynamic symbols (`dladdr`). A thread that does not
//! answer within [`ANSWER`] is listed with its state and what it waits in
//! (`/proc/self/task/TID/wchan`); so is one that blocks the signal (its
//! `SigBlk`), without being asked, and every one left once the threads
//! have been asked for [`BUDGET`].
//!
//! The handler is installed with `SA_RESTART`; a system call it interrupts
//! that the kernel does not restart (`poll`, `epoll_wait`) returns `EINTR`,
//! which every loop of metator's (and the libraries' it runs) takes as
//! "again". Only on Linux with glibc; elsewhere [`dump`] says it has none.

use std::time::Duration;

/// How long a thread has to answer.
pub const ANSWER: Duration = Duration::from_millis(100);

/// How long the threads are asked at most, in all: those left after it are
/// listed without their stack, so the watchdog speaks again on time.
pub const BUDGET: Duration = Duration::from_millis(500);

/// The most frames recorded of a thread.
const DEPTH: usize = 48;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod imp {
    use std::ffi::{CStr, c_int, c_void};
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::{ANSWER, DEPTH};

    static INSTALLED: AtomicBool = AtomicBool::new(false);
    /// The thread asked (its tid); minus it once its handler has taken the
    /// request, 0 when none is asked.
    static TARGET: AtomicI32 = AtomicI32::new(0);
    /// How many frames the handler recorded; `usize::MAX` until it has.
    static RECORDED: AtomicUsize = AtomicUsize::new(usize::MAX);
    static FRAMES: [AtomicUsize; DEPTH] = [const { AtomicUsize::new(0) }; DEPTH];
    /// One dump at a time.
    static DUMPING: Mutex<()> = Mutex::new(());

    pub fn signal() -> c_int {
        libc::SIGRTMIN() + 7
    }

    fn gettid() -> i32 {
        // SAFETY: gettid takes no arguments and cannot fail.
        unsafe { libc::syscall(libc::SYS_gettid) as i32 }
    }

    extern "C" fn handler(_: c_int) {
        // SAFETY: errno of this thread, saved and given back around what
        // the handler calls.
        let errno = unsafe { *libc::__errno_location() };
        let tid = gettid();
        if TARGET
            .compare_exchange(tid, -tid, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let mut buf = [std::ptr::null_mut::<c_void>(); DEPTH];
            // SAFETY: the buffer holds DEPTH pointers; backtrace was called
            // once before (`install`), so it allocates and loads nothing now.
            let n = unsafe { libc::backtrace(buf.as_mut_ptr(), DEPTH as c_int) }.max(0) as usize;
            for (slot, frame) in FRAMES.iter().zip(&buf[..n]) {
                slot.store(*frame as usize, Ordering::Relaxed);
            }
            RECORDED.store(n, Ordering::SeqCst);
        }
        // SAFETY: as above.
        unsafe { *libc::__errno_location() = errno };
    }

    pub fn install() -> bool {
        if INSTALLED.load(Ordering::SeqCst) {
            return true;
        }
        // Loads libgcc's unwinder now, outside any handler.
        let mut warm = [std::ptr::null_mut::<c_void>(); 4];
        // SAFETY: the buffer holds 4 pointers.
        unsafe { libc::backtrace(warm.as_mut_ptr(), 4) };
        // SAFETY: a zeroed sigaction with a handler of the right type, an
        // empty mask and SA_RESTART.
        let ok = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal(), &action, std::ptr::null_mut()) == 0
        };
        INSTALLED.store(ok, Ordering::SeqCst);
        ok
    }

    /// Asks one thread for its frames; `None` if it did not answer.
    fn frames_of(tid: i32) -> Option<Vec<usize>> {
        RECORDED.store(usize::MAX, Ordering::SeqCst);
        TARGET.store(tid, Ordering::SeqCst);
        // SAFETY: tgkill to a thread of this process, with a signal whose
        // handler is installed.
        let sent = unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), tid, signal()) } == 0;
        if !sent {
            TARGET.store(0, Ordering::SeqCst);
            return None;
        }
        let asked = Instant::now();
        loop {
            let n = RECORDED.load(Ordering::SeqCst);
            if n != usize::MAX {
                TARGET.store(0, Ordering::SeqCst);
                return Some(FRAMES[..n].iter().map(|f| f.load(Ordering::Relaxed)).collect());
            }
            if asked.elapsed() >= ANSWER {
                // Not taken yet: taken back, so a late handler does nothing.
                if TARGET
                    .compare_exchange(tid, 0, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    return None;
                }
                // Taken: it is writing; it will not take long.
                if asked.elapsed() >= ANSWER * 10 {
                    return None;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A function's symbol from an ELF symbol table.
    struct Symbol {
        start: u64,
        size: u64,
        name: String,
    }

    /// metator's own functions, from its symbol table; empty if it has none
    /// (stripped) or it cannot be read.
    fn own_symbols() -> Vec<Symbol> {
        read_symbols("/proc/self/exe").unwrap_or_default()
    }

    fn read_symbols(path: &str) -> std::io::Result<Vec<Symbol>> {
        let mut f = std::fs::File::open(path)?;
        let mut head = [0u8; 64];
        f.read_exact(&mut head)?;
        let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "not a 64-bit little-endian ELF file");
        if &head[..4] != b"\x7fELF" || head[4] != 2 || head[5] != 1 {
            return Err(bad());
        }
        let u16_at = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let u32_at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
        let u64_at = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"));
        let shoff = u64_at(&head, 0x28);
        let shentsize = u16_at(&head, 0x3a) as usize;
        let shnum = u16_at(&head, 0x3c) as usize;
        if shentsize < 64 || shnum == 0 {
            return Err(bad());
        }
        let mut sections = vec![0u8; shentsize * shnum];
        f.seek(SeekFrom::Start(shoff))?;
        f.read_exact(&mut sections)?;
        let section = |i: usize| &sections[i * shentsize..(i + 1) * shentsize];
        let Some(symtab) = (0..shnum).find(|&i| u32_at(section(i), 4) == 2) else {
            return Ok(Vec::new());
        };
        let read = |f: &mut std::fs::File, s: &[u8]| -> std::io::Result<Vec<u8>> {
            let (offset, size) = (u64_at(s, 0x18), u64_at(s, 0x20));
            let mut buf = vec![0u8; size as usize];
            f.seek(SeekFrom::Start(offset))?;
            f.read_exact(&mut buf)?;
            Ok(buf)
        };
        let link = u32_at(section(symtab), 0x28) as usize;
        if link >= shnum {
            return Err(bad());
        }
        let syms = read(&mut f, section(symtab))?;
        let strs = read(&mut f, section(link))?;
        let mut out: Vec<Symbol> = syms
            .chunks_exact(24)
            .filter(|s| s[4] & 0xf == 2 && u64_at(s, 8) != 0)
            .filter_map(|s| {
                let name = strs.get(u32_at(s, 0) as usize..)?;
                let end = name.iter().position(|&b| b == 0)?;
                Some(Symbol {
                    start: u64_at(s, 8),
                    size: u64_at(s, 16),
                    name: String::from_utf8_lossy(&name[..end]).into_owned(),
                })
            })
            .collect();
        out.sort_by_key(|s| s.start);
        Ok(out)
    }

    /// A mapping of `/proc/self/maps`: start, end, file offset, path.
    struct Map {
        start: u64,
        end: u64,
        offset: u64,
        path: String,
    }

    fn maps() -> Vec<Map> {
        let text = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
        text.lines()
            .filter_map(|line| {
                let mut f = line.split_whitespace();
                let (start, end) = f.next()?.split_once('-')?;
                let _perms = f.next()?;
                let offset = u64::from_str_radix(f.next()?, 16).ok()?;
                let _dev = f.next()?;
                let _inode = f.next()?;
                Some(Map {
                    start: u64::from_str_radix(start, 16).ok()?,
                    end: u64::from_str_radix(end, 16).ok()?,
                    offset,
                    path: f.collect::<Vec<_>>().join(" "),
                })
            })
            .collect()
    }

    /// Names addresses: metator's own from its symbols, the others' from the
    /// dynamic linker.
    struct Namer {
        exe: String,
        base: u64,
        symbols: Vec<Symbol>,
        maps: Vec<Map>,
    }

    impl Namer {
        fn new() -> Namer {
            let exe = std::fs::read_link("/proc/self/exe")
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let maps = maps();
            // Where the executable was loaded: its mapping of offset 0 (a
            // position-independent executable's addresses start at 0).
            let base = maps
                .iter()
                .find(|m| m.path == exe && m.offset == 0)
                .map_or(0, |m| m.start);
            Namer {
                exe,
                base,
                symbols: own_symbols(),
                maps,
            }
        }

        fn name(&self, addr: u64) -> String {
            // A return address: the call is the byte before it.
            let at = addr.saturating_sub(1);
            let map = self.maps.iter().find(|m| m.start <= at && at < m.end);
            if let Some(m) = map
                && m.path == self.exe
            {
                let vaddr = at - self.base;
                let i = self.symbols.partition_point(|s| s.start <= vaddr);
                if let Some(s) = i.checked_sub(1).map(|i| &self.symbols[i])
                    && (s.size == 0 || vaddr < s.start + s.size)
                {
                    return format!("{} +{:#x}", demangle(&s.name), vaddr - s.start);
                }
                return format!("metator +{vaddr:#x}");
            }
            // SAFETY: dladdr only reads the dynamic linker's tables; the
            // result's strings live as long as the library stays loaded.
            unsafe {
                let mut info: libc::Dl_info = std::mem::zeroed();
                if libc::dladdr(at as *const c_void, &mut info) != 0 {
                    let file = if info.dli_fname.is_null() {
                        "?".into()
                    } else {
                        CStr::from_ptr(info.dli_fname).to_string_lossy().into_owned()
                    };
                    let file = file.rsplit('/').next().unwrap_or("?").to_owned();
                    if !info.dli_sname.is_null() {
                        let name = CStr::from_ptr(info.dli_sname).to_string_lossy();
                        return format!("{} +{:#x} ({file})", demangle(&name), at - info.dli_saddr as u64);
                    }
                    return format!("{file} +{:#x}", at - info.dli_fbase as u64);
                }
            }
            match map {
                Some(m) => format!("{} +{:#x}", m.path, at - m.start + m.offset),
                None => format!("{addr:#x}"),
            }
        }
    }

    /// Whether a thread of this process blocks the dump's signal (its
    /// `SigBlk` mask in `/proc/self/task/TID/status`).
    fn blocks_signal(tid: i32) -> bool {
        let status = task_file(&tid.to_string(), "status");
        let Some(mask) = status
            .lines()
            .find_map(|l| l.strip_prefix("SigBlk:"))
            .and_then(|m| u64::from_str_radix(m.trim(), 16).ok())
        else {
            return false;
        };
        let bit = signal() - 1;
        (0..64).contains(&bit) && mask & (1 << bit) != 0
    }

    fn task_file(tid: &str, what: &str) -> String {
        std::fs::read_to_string(format!("/proc/self/task/{tid}/{what}"))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    }

    pub fn dump() -> String {
        let _one = DUMPING.lock().unwrap_or_else(|p| p.into_inner());
        if !INSTALLED.load(Ordering::SeqCst) {
            return "no stacks: the handler is not installed".into();
        }
        let me = gettid();
        let mut tids: Vec<i32> = std::fs::read_dir("/proc/self/task")
            .map(|d| d.filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok()).collect())
            .unwrap_or_default();
        tids.sort_unstable();
        // The main thread first (its tid is the process's id, the lowest).
        let asked = std::time::Instant::now();
        let mut stacks = Vec::new();
        for &tid in &tids {
            if tid == me {
                continue;
            }
            // A thread that blocks the signal never answers: Mesa's own
            // threads block every signal. Asked anyway, each cost the whole
            // answer time, and with dozens of them (a driver's threads for
            // every scene) the dump took seconds, during which the watchdog
            // said nothing more (found in a soak run: no line at all in 11 s).
            let frames = if blocks_signal(tid) {
                Err("blocks the signal")
            } else if asked.elapsed() >= super::BUDGET {
                Err("not asked: the dump's time ran out")
            } else {
                frames_of(tid).ok_or("did not answer")
            };
            stacks.push((tid, frames));
        }
        let namer = Namer::new();
        let mut out = String::new();
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{} threads", tids.len()));
        for (tid, frames) in stacks {
            let t = tid.to_string();
            let comm = task_file(&t, "comm");
            // The state is the field after the name in parentheses.
            let stat = task_file(&t, "stat");
            let state = stat
                .rsplit_once(')')
                .and_then(|(_, r)| r.split_whitespace().next())
                .unwrap_or("?");
            let wchan = task_file(&t, "wchan");
            let _ = std::fmt::Write::write_fmt(
                &mut out,
                format_args!(
                    "\nthread {tid} \"{comm}\" ({state}, in {})",
                    if wchan.is_empty() { "-" } else { &wchan }
                ),
            );
            match frames {
                Err(why) => {
                    let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\n    ({why})"));
                }
                Ok(frames) => {
                    let mut names: Vec<String> = frames.iter().map(|&f| namer.name(f as u64)).collect();
                    // The handler and the signal's return are not the thread's.
                    if let Some(i) = names
                        .iter()
                        .position(|n| n.contains("__restore_rt") || n.contains("sigreturn"))
                    {
                        names.drain(..=i);
                    }
                    for (i, name) in names.iter().enumerate() {
                        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\n    #{i} {name}"));
                    }
                }
            }
        }
        out
    }

    /// A Rust symbol in its legacy mangling (`_ZN...E`) made readable; any
    /// other name as it is.
    pub fn demangle(name: &str) -> String {
        let Some(mut rest) = name.strip_prefix("_ZN") else {
            return name.to_owned();
        };
        let mut parts = Vec::new();
        while let Some(c) = rest.chars().next() {
            if c == 'E' {
                break;
            }
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            let Ok(len) = rest[..digits].parse::<usize>() else {
                return name.to_owned();
            };
            let Some(part) = rest.get(digits..digits + len) else {
                return name.to_owned();
            };
            parts.push(part);
            rest = &rest[digits + len..];
        }
        if parts
            .last()
            .is_some_and(|p| p.len() == 17 && p.starts_with('h') && p[1..].chars().all(|c| c.is_ascii_hexdigit()))
        {
            parts.pop();
        }
        let joined = parts.join("::");
        let mut out = String::with_capacity(joined.len());
        let mut s = joined.as_str();
        while !s.is_empty() {
            if let Some(after) = s.strip_prefix('$')
                && let Some(end) = after.find('$')
            {
                let code = &after[..end];
                let text = match code {
                    "LT" => Some("<".to_owned()),
                    "GT" => Some(">".to_owned()),
                    "RF" => Some("&".to_owned()),
                    "BP" => Some("*".to_owned()),
                    "C" => Some(",".to_owned()),
                    "SP" => Some("@".to_owned()),
                    "LP" => Some("(".to_owned()),
                    "RP" => Some(")".to_owned()),
                    _ => code
                        .strip_prefix('u')
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .and_then(char::from_u32)
                        .map(String::from),
                };
                if let Some(text) = text {
                    out.push_str(&text);
                    s = &after[end + 1..];
                    continue;
                }
            }
            if let Some(after) = s.strip_prefix("..") {
                out.push_str("::");
                s = after;
                continue;
            }
            let c = s.chars().next().expect("not empty");
            out.push(c);
            s = &s[c.len_utf8()..];
        }
        out
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
mod imp {
    pub fn install() -> bool {
        false
    }

    pub fn dump() -> String {
        "no stacks on this system".into()
    }

    pub fn demangle(name: &str) -> String {
        name.to_owned()
    }
}

/// Installs the signal handler the dump needs; `false` where there is none.
pub fn install() -> bool {
    imp::install()
}

/// Every thread's stack but the caller's, named, one per paragraph.
pub fn dump() -> String {
    imp::dump()
}

/// A Rust symbol name made readable.
pub fn demangle(name: &str) -> String {
    imp::demangle(name)
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use std::sync::mpsc;

    #[inline(never)]
    fn waits_for_the_test(rx: &mpsc::Receiver<()>) {
        let _ = rx.recv();
        std::hint::black_box(());
    }

    #[test]
    fn every_thread_is_named_with_its_frames() {
        assert!(super::install());
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let t = std::thread::Builder::new()
            .name("stacks-test".into())
            .spawn(move || {
                ready_tx.send(()).unwrap();
                waits_for_the_test(&rx);
            })
            .unwrap();
        ready_rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let dump = super::dump();
        tx.send(()).unwrap();
        t.join().unwrap();
        let ours = dump
            .split("\nthread ")
            .find(|p| p.contains("\"stacks-test\""))
            .unwrap_or_else(|| panic!("the thread is listed: {dump}"));
        assert!(ours.contains("waits_for_the_test"), "its frames are named: {ours}");
    }

    /// Threads that block every signal (as Mesa's do) are listed without
    /// being asked, so twenty of them cost the dump nothing: before, each
    /// cost the whole answer time (100 ms), and a dump of 143 threads in an
    /// update that waited for slow frames was logged 2.8 s late.
    #[test]
    fn threads_that_block_the_signal_are_not_waited_for() {
        assert!(super::install());
        let (tx, rx) = mpsc::channel::<()>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        let (ready_tx, ready_rx) = mpsc::channel();
        let threads: Vec<_> = (0..20)
            .map(|_| {
                let (rx, ready) = (rx.clone(), ready_tx.clone());
                std::thread::Builder::new()
                    .name("stacks-masked".into())
                    .spawn(move || {
                        // SAFETY: a full set, applied to this thread only.
                        unsafe {
                            let mut all: libc::sigset_t = std::mem::zeroed();
                            libc::sigfillset(&mut all);
                            libc::pthread_sigmask(libc::SIG_BLOCK, &all, std::ptr::null_mut());
                        }
                        ready.send(()).unwrap();
                        let _ = rx.lock().unwrap().recv();
                    })
                    .unwrap()
            })
            .collect();
        for _ in 0..20 {
            ready_rx.recv().unwrap();
        }
        let started = std::time::Instant::now();
        let dump = super::dump();
        let took = started.elapsed();
        drop(tx);
        for t in threads {
            t.join().unwrap();
        }
        let masked = dump.matches("\"stacks-masked\"").count();
        assert_eq!(masked, 20, "{dump}");
        assert!(dump.matches("(blocks the signal)").count() >= 20, "{dump}");
        assert!(took < std::time::Duration::from_secs(1), "the dump took {took:?}");
    }

    #[test]
    fn legacy_names_are_made_readable() {
        assert_eq!(
            super::demangle("_ZN7metator4conn2Wm6update17h0123456789abcdefE"),
            "metator::conn::Wm::update"
        );
        assert_eq!(
            super::demangle(
                "_ZN4core3ptr85drop_in_place$LT$std..rt..lang_start$LT$$LP$$RP$$GT$..$u7b$$u7b$closure$u7d$$u7d$$GT$17h0123456789abcdefE"
            ),
            "core::ptr::drop_in_place<std::rt::lang_start<()>::{{closure}}>"
        );
        assert_eq!(super::demangle("poll"), "poll");
    }
}
