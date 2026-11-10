//! Host memory for worker admission.
//!
//! The library forbids unsafe code, and the standard library has no portable
//! memory query. This module lives in the binary so the command line and the
//! desktop search can share one reader. A failed read returns None; admission
//! then keeps its CPU and throughput limits.

use pokebrute::search::MemorySample;

/// Available host memory and the resident size of process `pid`, in bytes.
pub fn sample(pid: u32) -> Option<MemorySample> {
    let available = available_bytes()?;
    let worker_resident = resident_bytes(pid)?;
    (worker_resident > 0).then_some(MemorySample {
        available,
        worker_resident,
    })
}

#[cfg(target_os = "linux")]
fn available_bytes() -> Option<u64> {
    available_from_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

#[cfg(target_os = "linux")]
fn resident_bytes(pid: u32) -> Option<u64> {
    resident_from_status(&std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?)
}

/// `MemAvailable` from `/proc/meminfo`, in bytes.
#[cfg(target_os = "linux")]
fn available_from_meminfo(text: &str) -> Option<u64> {
    kilobytes(text, "MemAvailable:")
}

/// `VmRSS` from `/proc/<pid>/status`, in bytes.
#[cfg(target_os = "linux")]
fn resident_from_status(text: &str) -> Option<u64> {
    kilobytes(text, "VmRSS:")
}

#[cfg(target_os = "linux")]
fn kilobytes(text: &str, label: &str) -> Option<u64> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some(label) {
            let kilobytes: u64 = parts.next()?.parse().ok()?;
            return Some(kilobytes.saturating_mul(1024));
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn available_bytes() -> Option<u64> {
    // SAFETY: os_proc_available_memory is in libSystem and takes no pointers.
    // It returns how many bytes this process can allocate. macOS 11 and later.
    let available = unsafe { os_proc_available_memory() };
    (available > 0).then_some(available)
}

#[cfg(target_os = "macos")]
fn resident_bytes(pid: u32) -> Option<u64> {
    let mut info = ProcTaskInfo::default();
    let size = std::mem::size_of::<ProcTaskInfo>();
    let wrote = i32::try_from(size).ok()?;
    // SAFETY: info is a zeroed ProcTaskInfo and wrote is its size. proc_pidinfo
    // writes at most that many bytes. The resident size is only read when the
    // call reports at least the first two u64 fields.
    let written = unsafe {
        proc_pidinfo(
            i32::try_from(pid).ok()?,
            PROC_PIDTASKINFO,
            0,
            (&mut info as *mut ProcTaskInfo).cast(),
            wrote,
        )
    };
    (written >= 16 && info.resident_size > 0).then_some(info.resident_size)
}

#[cfg(target_os = "macos")]
const PROC_PIDTASKINFO: i32 = 4;

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Default)]
struct ProcTaskInfo {
    virtual_size: u64,
    resident_size: u64,
    total_user: u64,
    total_system: u64,
    threads_user: u64,
    threads_system: u64,
    policy: i32,
    faults: i32,
    pageins: i32,
    cow_faults: i32,
    messages_sent: i32,
    messages_received: i32,
    syscalls_mach: i32,
    syscalls_unix: i32,
    csw: i32,
    threadnum: i32,
    numrunning: i32,
    priority: i32,
}

#[cfg(target_os = "macos")]
#[link(name = "c")]
unsafe extern "C" {
    // No pointers. The returned count is the whole result.
    safe fn os_proc_available_memory() -> u64;
    unsafe fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut u8,
        buffersize: i32,
    ) -> i32;
}

#[cfg(target_os = "windows")]
fn available_bytes() -> Option<u64> {
    let mut status = MemoryStatusEx {
        length: u32::try_from(std::mem::size_of::<MemoryStatusEx>()).ok()?,
        ..MemoryStatusEx::default()
    };
    // SAFETY: status is a MemoryStatusEx whose length field is its size.
    // GlobalMemoryStatusEx writes the rest of that struct.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0 && status.avail_phys > 0).then_some(status.avail_phys)
}

#[cfg(target_os = "windows")]
fn resident_bytes(pid: u32) -> Option<u64> {
    let cb = u32::try_from(std::mem::size_of::<ProcessMemoryCounters>()).ok()?;
    // SAFETY: OpenProcess returns an owned handle or null. The handle is closed
    // before this function returns. K32GetProcessMemoryInfo writes into
    // counters, whose cb field is the struct size, and no other thread uses
    // that handle.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut counters = ProcessMemoryCounters {
            cb,
            ..ProcessMemoryCounters::default()
        };
        let ok = K32GetProcessMemoryInfo(process, &mut counters, cb);
        let _ = CloseHandle(process);
        (ok != 0 && counters.working_set_size > 0)
            .then_some(u64::try_from(counters.working_set_size).unwrap_or(u64::MAX))
    }
}

#[cfg(target_os = "windows")]
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
unsafe extern "system" {
    unsafe fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    unsafe fn K32GetProcessMemoryInfo(
        process: *mut std::ffi::c_void,
        counters: *mut ProcessMemoryCounters,
        cb: u32,
    ) -> i32;
    unsafe fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
    unsafe fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn available_bytes() -> Option<u64> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn resident_bytes(_pid: u32) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_reports_available_memory_and_a_resident_size() {
        let sample = sample(std::process::id()).expect("host reports memory for this process");
        assert!(sample.available > 0);
        assert!(sample.worker_resident > 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn meminfo_and_status_use_the_labeled_kilobyte_fields() {
        let meminfo = "MemTotal:       1000 kB\nMemFree:         100 kB\nMemAvailable:   2048 kB\n";
        assert_eq!(available_from_meminfo(meminfo), Some(2048 * 1024));
        assert_eq!(available_from_meminfo("MemTotal: 1000 kB\n"), None);
        let status = "Name: pokebrute\nVmRSS:      4096 kB\nVmSize:  8192 kB\n";
        assert_eq!(resident_from_status(status), Some(4096 * 1024));
        assert_eq!(resident_from_status("Name: pokebrute\n"), None);
    }
}
