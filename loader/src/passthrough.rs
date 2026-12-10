//! Passthrough stubs for the 7 exports that System32's secur32.dll implements itself, plus 5
//! SSPICLI forwarders that MSVC's linker refuses to emit as forwarders (the real secur32
//! forwards them on, and GetProcAddress follows that). The other 86 are plain forwarders in
//! `secur32.def`.
//!
//! Each stub is a naked function: it saves the four integer argument registers, asks
//! `weener_resolve` for the real function (loading `%SystemRoot%\System32\secur32.dll` by
//! full path on first use, never from DllMain), restores the registers and tail-jumps. The
//! real function therefore sees exactly the original arguments and return address, whatever
//! its signature. None of these functions take floating-point arguments.

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

const NAMES: [&std::ffi::CStr; 12] = [
    c"GetComputerObjectNameA",
    c"GetComputerObjectNameW",
    c"SecpFreeMemory",
    c"SecpTranslateName",
    c"SecpTranslateNameEx",
    c"TranslateNameA",
    c"TranslateNameW",
    c"SealMessage",
    c"SeciAllocateAndSetCallFlags",
    c"SeciAllocateAndSetIPAddress",
    c"SeciFreeCallContext",
    c"UnsealMessage",
];

static REAL_MODULE: AtomicUsize = AtomicUsize::new(0);
static RESOLVED: [AtomicUsize; 12] = [const { AtomicUsize::new(0) }; 12];

/// Returned when the real function can't be found: behaves like a failed call (returns 0).
extern "system" fn unavailable() -> usize {
    0
}

extern "C" fn weener_resolve(index: u32) -> usize {
    let i = index as usize;
    let cached = RESOLVED[i].load(Ordering::Acquire);
    if cached != 0 {
        return cached;
    }
    let mut module = REAL_MODULE.load(Ordering::Acquire);
    if module == 0 {
        let mut buf = [0u16; 512];
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() - 20 {
            return unavailable as *const () as usize;
        }
        let mut path: Vec<u16> = buf[..n].to_vec();
        path.extend("\\secur32.dll".encode_utf16());
        path.push(0);
        module = unsafe { LoadLibraryW(path.as_ptr()) } as usize;
        if module == 0 {
            return unavailable as *const () as usize;
        }
        REAL_MODULE.store(module, Ordering::Release);
    }
    let f = unsafe { GetProcAddress(module as HMODULE, NAMES[i].as_ptr().cast()) }.map_or(unavailable as *const () as usize, |p| p as usize);
    RESOLVED[i].store(f, Ordering::Release);
    f
}

macro_rules! passthrough {
    ($name:ident, $index:expr) => {
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name() {
            core::arch::naked_asm!(
                "push rcx",
                "push rdx",
                "push r8",
                "push r9",
                "sub rsp, 0x28",
                "mov ecx, {index}",
                "call {resolve}",
                "add rsp, 0x28",
                "pop r9",
                "pop r8",
                "pop rdx",
                "pop rcx",
                "jmp rax",
                index = const $index,
                resolve = sym weener_resolve,
            )
        }
    };
}

passthrough!(weener_GetComputerObjectNameA, 0);
passthrough!(weener_GetComputerObjectNameW, 1);
passthrough!(weener_SecpFreeMemory, 2);
passthrough!(weener_SecpTranslateName, 3);
passthrough!(weener_SecpTranslateNameEx, 4);
passthrough!(weener_TranslateNameA, 5);
passthrough!(weener_TranslateNameW, 6);
passthrough!(weener_SealMessage, 7);
passthrough!(weener_SeciAllocateAndSetCallFlags, 8);
passthrough!(weener_SeciAllocateAndSetIPAddress, 9);
passthrough!(weener_SeciFreeCallContext, 10);
passthrough!(weener_UnsealMessage, 11);
