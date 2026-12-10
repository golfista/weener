//! The local network sockets epicd uses to find and talk to the user's other weener PCs (local
//! game transfers, remote downloads; epicd/src/lan.rs).
//!
//! They are opened here, in steam.exe, and handed to epicd like the CDP pipes (user, 2026-12-09:
//! "steam does not ask, can you make it reuse steams"). Windows' firewall judges a socket by the
//! program that opened it, so these get Steam's own firewall rule (steam.exe, all networks): no
//! "Allow access" prompt and no rule of weener's own. Only socket creation happens here; every
//! byte is read and written by epicd.

use std::sync::OnceLock;

use windows_sys::Win32::Networking::WinSock::{
    AF_INET, INVALID_SOCKET, IN_ADDR, IPPROTO_TCP, IPPROTO_UDP, SO_BROADCAST, SO_EXCLUSIVEADDRUSE, SOCK_DGRAM, SOCK_STREAM, SOCKADDR, SOCKADDR_IN, SOCKET, SOL_SOCKET, SOMAXCONN, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED,
    WSADATA, WSASocketW, WSAStartup, bind, closesocket, listen, setsockopt,
};

/// weener's port on the local network: TCP for transfers and commands, UDP for finding peers.
/// Not one of Steam's (27031-27037, 27040).
pub const PORT: u16 = 27046;

static SOCKETS: OnceLock<Option<(usize, usize)>> = OnceLock::new();

/// (TCP listener, UDP socket), opened once for this Steam session; None if the port is taken.
pub fn sockets() -> Option<(usize, usize)> {
    *SOCKETS.get_or_init(|| {
        let r = unsafe { open() };
        match r {
            Ok(s) => {
                crate::log(&format!("local network sockets ready on port {PORT}"));
                Some(s)
            }
            Err(e) => {
                crate::log(&format!("local network sockets not opened ({e}); weener runs without local transfers"));
                None
            }
        }
    })
}

unsafe fn open() -> Result<(usize, usize), String> {
    let mut wsa: WSADATA = unsafe { std::mem::zeroed() };
    if unsafe { WSAStartup(0x0202, &mut wsa) } != 0 {
        return Err("WSAStartup failed".into());
    }
    let tcp = unsafe { socket(SOCK_STREAM, IPPROTO_TCP) }?;
    if let Err(e) = unsafe { bind_any(tcp) }.and_then(|_| if unsafe { listen(tcp, SOMAXCONN as i32) } == 0 { Ok(()) } else { Err("listen failed".into()) }) {
        unsafe { closesocket(tcp) };
        return Err(e);
    }
    let udp = match unsafe { socket(SOCK_DGRAM, IPPROTO_UDP) } {
        Ok(s) => s,
        Err(e) => {
            unsafe { closesocket(tcp) };
            return Err(e);
        }
    };
    let on: i32 = 1;
    unsafe { setsockopt(udp, SOL_SOCKET, SO_BROADCAST, (&on as *const i32).cast(), 4) };
    if let Err(e) = unsafe { bind_any(udp) } {
        unsafe { closesocket(tcp) };
        unsafe { closesocket(udp) };
        return Err(e);
    }
    Ok((tcp, udp))
}

unsafe fn socket(kind: i32, proto: i32) -> Result<SOCKET, String> {
    // Overlapped like Rust's own sockets; inheritable only while epicd starts (lib.rs).
    // Not inheritable by default (lib.rs marks them inheritable just for epicd's start); sockets
    // accepted on the listener take this too, so none leaks into programs epicd starts.
    let s = unsafe { WSASocketW(AF_INET as i32, kind, proto, std::ptr::null(), 0, WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT) };
    if s == INVALID_SOCKET { Err("socket failed".into()) } else { Ok(s) }
}

/// Binds 0.0.0.0:PORT, exclusively (no other program can take the port over).
unsafe fn bind_any(s: SOCKET) -> Result<(), String> {
    let on: i32 = 1;
    unsafe { setsockopt(s, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (&on as *const i32).cast(), 4) };
    let mut addr: SOCKADDR_IN = unsafe { std::mem::zeroed() };
    addr.sin_family = AF_INET;
    addr.sin_port = PORT.to_be();
    addr.sin_addr = IN_ADDR { S_un: unsafe { std::mem::zeroed() } };
    if unsafe { bind(s, (&addr as *const SOCKADDR_IN).cast::<SOCKADDR>(), size_of::<SOCKADDR_IN>() as i32) } != 0 {
        return Err(format!("port {PORT} is in use"));
    }
    Ok(())
}
