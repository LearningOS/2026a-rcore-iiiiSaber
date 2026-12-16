//! Process management syscalls
use crate::mm::{MapPermission, PTEFlags, PageTable};
use crate::task::{
    change_program_brk, current_user_token, exit_current_and_run_next, mmap_current,
    munmap_current, suspend_current_and_run_next, syscall_count,
};
use crate::timer::get_time_us;

#[repr(C)]
#[derive(Debug)]
pub struct TimeVal {
    pub sec: usize,
    pub usec: usize,
}

/// task exits and submit an exit code
pub fn sys_exit(_exit_code: i32) -> ! {
    trace!("kernel: sys_exit");
    exit_current_and_run_next();
    panic!("Unreachable in sys_exit!");
}

/// current task gives up resources for other tasks
pub fn sys_yield() -> isize {
    trace!("kernel: sys_yield");
    suspend_current_and_run_next();
    0
}

/// Write the current time, in seconds and microseconds, to user memory.
pub fn sys_get_time(ts: *mut TimeVal, _tz: usize) -> isize {
    trace!("kernel: sys_get_time");
    let us = get_time_us();
    // codex give me hint for use this method.
    let sec = (us / 1_000_000).to_ne_bytes();
    let usec = (us % 1_000_000).to_ne_bytes();
    let mut bytes = [0; core::mem::size_of::<TimeVal>()];
    // codex give me hint for use this method.
    bytes[..sec.len()].copy_from_slice(&sec);
    bytes[sec.len()..].copy_from_slice(&usec);
    let table = PageTable::from_token(current_user_token());
    table.copy_to_user(ts as usize, &bytes).map_or(-1, |()| 0)
}

/// Read or write a user byte, or query this task's syscall count.
pub fn sys_trace(trace_request: usize, id: usize, data: usize) -> isize {
    trace!("kernel: sys_trace");
    // codex suggests to use match.
    let access = match trace_request {
        0 => PTEFlags::R,
        1 => PTEFlags::W,
        2 => return syscall_count(id) as isize,
        _ => return -1,
    };
    let table = PageTable::from_token(current_user_token());
    let Some(pa) = table.translate_user_addr(id, access) else {
        return -1;
    };
    // The kernel identity maps the frame resolved by the user page table.
    unsafe {
        if trace_request == 0 {
            (pa.0 as *const u8).read_volatile() as isize
        } else {
            (pa.0 as *mut u8).write_volatile(data as u8);
            0
        }
    }
}

/// Map zeroed user pages at a page-aligned address.
pub fn sys_mmap(start: usize, len: usize, prot: usize) -> isize {
    trace!("kernel: sys_mmap");
    if prot == 0 || prot & (!0b111) != 0 {
        return -1;
    }
    // The syscall's R/W/X bits start at bit 0. The corresponding PTE bits start at bit 1.
    // codex give me hint to use this method.
    let permission = MapPermission::from_bits_truncate((prot as u8) << 1) | MapPermission::U;
    mmap_current(start, len, permission).map_or(-1, |()| 0)
}

/// Release previously mapped anonymous pages.
pub fn sys_munmap(start: usize, len: usize) -> isize {
    trace!("kernel: sys_munmap");
    munmap_current(start, len).map_or(-1, |()| 0)
}
/// change data segment size
pub fn sys_sbrk(size: i32) -> isize {
    trace!("kernel: sys_sbrk");
    if let Some(old_brk) = change_program_brk(size) {
        old_brk as isize
    } else {
        -1
    }
}
