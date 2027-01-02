//! The memory of the machine, of which the console has 471 MiB and no swap.

use std::fs::File;
use std::io;
use std::path::Path;

const MACHINE: &str = "/proc/meminfo";
const PROGRAM: &str = "/proc/self/status";

/// With less than this, buffers and caches must stay small.
const SCARCE_BELOW_BYTES: u64 = 1_536 * 1024 * 1024;

/// What the log tells. Linux before 3.14, such as the console's, does not say how much memory is
/// available, only what that consists of.
const LOGGED: [&str; 9] = [
    "MemTotal",
    "MemFree",
    "MemAvailable",
    "Buffers",
    "Cached",
    "Shmem",
    "AnonPages",
    "VmHWM",
    "VmRSS",
];

/// All physical memory in bytes, or 0 if unknown.
pub fn total_bytes() -> u64 {
    let text = std::fs::read_to_string(MACHINE).unwrap_or_default();
    let total = entries(&text).find(|(name, _)| *name == "MemTotal");
    let kib = total.and_then(|(_, value)| value.split_whitespace().next()?.parse::<u64>().ok());
    kib.unwrap_or(0).saturating_mul(1024)
}

pub fn is_scarce() -> bool {
    (1..SCARCE_BELOW_BYTES).contains(&total_bytes())
}

/// The machine's memory and this program's share of it in one line.
pub fn summary() -> String {
    let files = [MACHINE, PROGRAM].map(|path| std::fs::read_to_string(path).unwrap_or_default());
    summary_of(&files)
}

/// How many pages this program had to read from disk so far. With too little memory, it reads its
/// own code again and again.
pub fn disk_reads() -> u64 {
    // SAFETY: the system fills in the numbers, which are valid as zeros.
    unsafe {
        let mut used = std::mem::zeroed::<libc::rusage>();
        libc::getrusage(libc::RUSAGE_SELF, &mut used);
        u64::try_from(used.ru_majflt).unwrap_or(0)
    }
}

/// A file's contents for the rest of the game. They stay on disk: the system reads what is needed
/// and may forget it again, which it cannot do with a copy in this program's memory.
pub fn file(path: &Path) -> io::Result<&'static [u8]> {
    let file = File::open(path)?;
    // SAFETY: nothing writes to the game's files while it runs.
    let contents = unsafe { memmap2::Mmap::map(&file)? };
    Ok(Box::leak(Box::new(contents)))
}

/// Gives memory back to the system that was freed but kept for later.
pub fn release_unused() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: the allocator locks whatever it trims.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn summary_of(files: &[String]) -> String {
    let all = files.iter().flat_map(|text| entries(text));
    let logged = all.filter(|(name, _)| LOGGED.contains(name));
    let parts: Vec<_> = logged
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    parts.join(" ")
}

/// The names and values in a file such as `/proc/meminfo`.
fn entries(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let lines = text.lines().filter_map(|line| line.split_once(':'));
    lines.map(|(name, value)| (name, value.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_tells_what_is_free_on_an_old_kernel() {
        let machine = "MemTotal:         482304 kB\n\
                       MemFree:           61220 kB\n\
                       Buffers:            1024 kB\n\
                       Cached:           152000 kB\n\
                       SwapCached:            0 kB\n\
                       AnonPages:        201000 kB\n\
                       Shmem:               812 kB\n";
        let program = "Name:\tcinnabar\nVmHWM:\t  180000 kB\nVmRSS:\t  170000 kB\n";
        assert_eq!(
            summary_of(&[machine.into(), program.into()]),
            "MemTotal=482304 kB MemFree=61220 kB Buffers=1024 kB Cached=152000 kB \
             AnonPages=201000 kB Shmem=812 kB VmHWM=180000 kB VmRSS=170000 kB"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_stays_on_disk_while_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("world");
        std::fs::write(&path, b"blocks").unwrap();
        let contents = file(&path).unwrap();
        assert_eq!(contents, b"blocks");
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let mapped = maps.lines().any(|line| {
            let (start, _) = line.split_once('-').unwrap();
            usize::from_str_radix(start, 16) == Ok(contents.as_ptr().addr())
                && line.ends_with(path.to_str().unwrap())
        });
        assert!(mapped, "it takes memory of its own");
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn freed_memory_goes_back_to_the_system() {
        // Too small for a mapping of its own, and followed by memory that stays in use,
        // which an optimized build would leave out unseen.
        let [freed, kept] = [(); 2].map(|()| std::hint::black_box(vec![1_u8; 64 * 1024]));
        // SAFETY: asks for a constant of the system.
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        let page = freed.as_ptr().addr().next_multiple_of(page_size);
        let in_memory = || {
            let mut state = 0;
            // SAFETY: only writes the state of one page, whether or not that is mapped.
            let result = unsafe { libc::mincore(page as *mut _, 1, &mut state) };
            result == 0 && state & 1 == 1
        };
        drop(freed);
        assert!(in_memory(), "freeing gives it back already");
        release_unused();
        assert!(!in_memory());
        drop(kept);
    }
}
