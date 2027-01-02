//! The memory of the machine, of which the console has 471 MiB and no swap.

use std::fs::File;
use std::io;
use std::path::Path;

const MACHINE: &str = "/proc/meminfo";
const PROGRAM: &str = "/proc/self/status";
const MAPPINGS: &str = "/proc/self/smaps";

/// With less than this, buffers and caches must stay small.
const SCARCE_BELOW_BYTES: u64 = 1_536 * 1024 * 1024;

/// What the log tells. Linux before 3.14, such as the console's, does not say how much memory is
/// available, only what that consists of. `Shmem` and `Mapped` are part of `Cached`.
const LOGGED: [&str; 13] = [
    "MemTotal",
    "MemFree",
    "MemAvailable",
    "Buffers",
    "Cached",
    "Shmem",
    "Mapped",
    "AnonPages",
    "Slab",
    "KernelStack",
    "PageTables",
    "VmHWM",
    "VmRSS",
];

/// What the system can hand out without taking it from a program: unused memory, and files that it
/// can read again.
const SPARE: [&str; 3] = ["MemFree", "Buffers", "Cached"];

/// All physical memory in bytes, or 0 if unknown.
pub fn total_bytes() -> u64 {
    sum_kib(&read(MACHINE), &["MemTotal"]).unwrap_or(0) * 1024
}

/// How many bytes the system can still hand out, if that is known.
pub fn spare_bytes() -> Option<u64> {
    Some(sum_kib(&read(MACHINE), &SPARE)? * 1024)
}

pub fn is_scarce() -> bool {
    (1..SCARCE_BELOW_BYTES).contains(&total_bytes())
}

/// The machine's memory and this program's share of it in one line.
pub fn summary() -> String {
    let [machine, program, mappings] = [MACHINE, PROGRAM, MAPPINGS].map(read);
    let mut parts = vec![summary_of(&[&machine, &program])];
    parts.extend(shares_of(&program, &mappings));
    parts.join(" ")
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

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn summary_of(files: &[&str]) -> String {
    let all = files.iter().flat_map(|text| entries(text));
    let logged = all.filter(|(name, _)| LOGGED.contains(name));
    let parts: Vec<_> = logged
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    parts.join(" ")
}

/// What this program's `VmRSS` consists of: memory of its own, pages of files, and the graphics
/// driver's memory for it, which the driver adds to the sum but to none of the `mappings`, and the
/// machine's numbers leave out.
fn shares_of(program: &str, mappings: &str) -> Option<String> {
    let [all, mapped, own] = [
        (program, "VmRSS"),
        (mappings, "Rss"),
        (mappings, "Anonymous"),
    ]
    .map(|(text, name)| sum_kib(text, &[name]));
    let (all, mapped, own) = (all?, mapped?, own?);
    let (files, driver) = (mapped.saturating_sub(own), all.saturating_sub(mapped));
    Some(format!("Own={own} kB Files={files} kB Driver={driver} kB"))
}

/// Adds up all numbers that `text` has under one of `names`. `None` without any.
fn sum_kib(text: &str, names: &[&str]) -> Option<u64> {
    let named = entries(text).filter(|(name, _)| names.contains(name));
    named
        .filter_map(|(_, value)| value.split_whitespace().next()?.parse::<u64>().ok())
        .reduce(u64::saturating_add)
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
                       Mapped:            61000 kB\n\
                       Shmem:               812 kB\n\
                       Slab:              11000 kB\n\
                       KernelStack:        1500 kB\n\
                       PageTables:         2400 kB\n\
                       VmallocTotal:     573440 kB\n";
        let program = "Name:\tcinnabar\nVmHWM:\t  180000 kB\nVmRSS:\t  170000 kB\n";
        assert_eq!(
            summary_of(&[machine, program]),
            "MemTotal=482304 kB MemFree=61220 kB Buffers=1024 kB Cached=152000 kB \
             AnonPages=201000 kB Mapped=61000 kB Shmem=812 kB Slab=11000 kB KernelStack=1500 kB \
             PageTables=2400 kB VmHWM=180000 kB VmRSS=170000 kB"
        );
    }

    #[test]
    fn the_log_tells_the_programs_memory_from_the_drivers() {
        let mappings = "00010000-00c00000 r-xp 00000000 08:11 42         /mnt/cinnabar-thea1200\n\
                        Size:              12224 kB\n\
                        Rss:                9000 kB\n\
                        Anonymous:             0 kB\n\
                        01000000-09000000 rw-p 00000000 00:00 0          [heap]\n\
                        Size:             131072 kB\n\
                        Rss:              110000 kB\n\
                        Anonymous:        110000 kB\n\
                        a0000000-a2000000 rw-s 00041000 00:05 7777       /dev/mali0\n\
                        Size:              32768 kB\n\
                        Rss:                   0 kB\n\
                        Anonymous:             0 kB\n";
        let program = "Name:\tcinnabar\nVmRSS:\t  200000 kB\n";
        assert_eq!(
            shares_of(program, mappings).unwrap(),
            "Own=110000 kB Files=9000 kB Driver=81000 kB"
        );
        assert_eq!(shares_of(program, ""), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_numbers_are_those_of_this_machine() {
        assert!((1..=total_bytes()).contains(&spare_bytes().unwrap()));
        let summary = summary();
        for name in ["MemTotal=", "VmRSS=", "Own=", "Files=", "Driver="] {
            assert!(summary.contains(name), "no {name} in {summary}");
        }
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
