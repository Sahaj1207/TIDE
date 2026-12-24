//! Sleep, lock, restart, shut down and log out, for the TIDE menu.
//!
//! Apps are asked to close first and can say no (unsaved work), as when
//! these are chosen from the Start menu.

use crate::elog;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, BOOLEAN, HANDLE, LUID};
use windows::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[derive(Clone, Copy)]
pub enum End {
    Restart,
    ShutDown,
    LogOut,
}

pub fn lock() {
    if crate::only_staged("lock") {
        return;
    }
    unsafe { LockWorkStation() };
}

pub fn sleep() {
    if crate::only_staged("sleep") {
        return;
    }
    allow();
    // Off this thread: it returns only once the PC wakes.
    std::thread::spawn(|| unsafe {
        SetSuspendState(BOOLEAN(0), BOOLEAN(0), BOOLEAN(0));
    });
}

pub fn end(how: End) {
    if crate::only_staged("end the session") {
        return;
    }
    let flags = match how {
        End::Restart => EWX_REBOOT,
        End::ShutDown => EWX_POWEROFF,
        End::LogOut => EWX_LOGOFF,
    };
    allow();
    unsafe {
        if !ExitWindowsEx(flags, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED).as_bool() {
            elog!("Windows didn't allow that: {}", windows::core::Error::from_win32().message());
        }
    }
}

/// Windows asks a program to switch on its right to do this first.
fn allow() {
    unsafe {
        let mut token = HANDLE::default();
        if !OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).as_bool() {
            return;
        }
        let mut id = LUID::default();
        if LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut id).as_bool() {
            let one = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(token, false, Some(&one), 0, None, None);
        }
        CloseHandle(token);
    }
}
