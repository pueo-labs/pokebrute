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
#[allow(deprecated)] // libc::mach_host_self; mach2 is not a project dependency.
fn available_bytes() -> Option<u64> {
    // os_proc_available_memory returns 0 for a process that is not an app.
    // Admission needs host memory, the same kind of figure Linux reports as
    // MemAvailable: free pages plus inactive and speculative pages, which the
    // kernel can reclaim.
    // SAFETY: vm_statistics64 is a plain C struct. Zero is a valid bit pattern,
    // and host_statistics64 overwrites it before any field is read.
    let mut stats = unsafe { std::mem::zeroed::<libc::vm_statistics64>() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: stats is a zeroed vm_statistics64 and count is the field count
    // libc derives from that struct. host_statistics64 writes into stats and
    // updates count. mach_host_self returns the host port for this call.
    let result = unsafe {
        libc::host_statistics64(
            libc::mach_host_self(),
            libc::HOST_VM_INFO64,
            (&mut stats as *mut libc::vm_statistics64).cast(),
            &mut count,
        )
    };
    if result != libc::KERN_SUCCESS {
        return None;
    }
    let pages = u64::from(stats.free_count)
        .saturating_add(u64::from(stats.inactive_count))
        .saturating_add(u64::from(stats.speculative_count));
    // SAFETY: sysconf(_SC_PAGESIZE) takes a constant and returns the page size
    // or -1. It does not write through a pointer.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let page = u64::try_from(page).ok().filter(|page| *page > 0)?;
    Some(pages.saturating_mul(page))
}

#[cfg(target_os = "macos")]
fn resident_bytes(pid: u32) -> Option<u64> {
    // SAFETY: proc_taskinfo is a plain C struct. Zero is a valid bit pattern,
    // and proc_pidinfo overwrites it before any field is read.
    let mut info = unsafe { std::mem::zeroed::<libc::proc_taskinfo>() };
    let size = i32::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
    // SAFETY: info is a zeroed proc_taskinfo and size is its byte length.
    // proc_pidinfo writes at most that many bytes. The resident field is read
    // only when the call reports that it wrote the struct.
    let written = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    (written >= size && info.pti_resident_size > 0).then_some(info.pti_resident_size)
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
        let pid = std::process::id();
        let available = available_bytes().unwrap_or(0);
        let resident = resident_bytes(pid).unwrap_or(0);
        assert!(available > 0, "available bytes were {available}");
        assert!(resident > 0, "resident bytes of pid {pid} were {resident}");
        let sample = sample(pid).expect("host reports memory for this process");
        assert_eq!(sample.available, available);
        assert_eq!(sample.worker_resident, resident);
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
