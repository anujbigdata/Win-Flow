//! Authenticated local Win32 Named Pipe transport & single-instance daemon mutex.
//!
//! Security model:
//! - Pipes are created with `PIPE_REJECT_REMOTE_CLIENTS` and an explicit current-user-only
//!   security descriptor built dynamically from the process token SID (`D:P(A;;GA;;;<USER_SID>)`).
//! - Every connecting stream must present a 256-bit cryptographically random hex session token
//!   generated via `BCryptGenRandom` and checked in constant time before any payload frame flows.
//! - Framed payloads are length-prefixed `[u32 little-endian len][bytes]` and capped at `MAX_FRAME_BYTES`.

#![cfg(target_os = "windows")]

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError,
    HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};
use windows::core::{PCWSTR, PWSTR};

/// Hard cap on a single IPC payload frame (4 MiB) to guard against malformed lengths.
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_AUTH_LINE_BYTES: usize = 256;
const PIPE_BUF_BYTES: u32 = 64 * 1024;

/// Generates a 256-bit cryptographically random 64-char hex session token.
pub fn random_hex_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    // SAFETY: `bytes` is a valid writable buffer and BCRYPT_USE_SYSTEM_PREFERRED_RNG uses OS CSPRNG.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(format!("BCryptGenRandom failed: {:?}", status));
    }
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// Constant-time comparison preventing byte-by-byte timing leaks during pipe auth checks.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Single-instance named mutex held for the lifetime of the daemon process.
pub struct DaemonInstanceGuard {
    handle: HANDLE,
}

// SAFETY: A Windows mutex handle created by this process can safely be closed from its owning
// teardown path (no thread-affine unlock needed since `bInitialOwner` is false).
unsafe impl Send for DaemonInstanceGuard {}
unsafe impl Sync for DaemonInstanceGuard {}

impl DaemonInstanceGuard {
    /// Tries to claim the per-user Win-Flow daemon mutex (`Local\WinFlow-Daemon-Lock-v1`).
    /// Returns `Ok(Some(guard))` if acquired, or `Ok(None)` if another daemon already owns it.
    pub fn try_acquire(name: &str) -> Result<Option<Self>, String> {
        let wide: Vec<u16> = std::ffi::OsStr::new(name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is NUL-terminated; initial owner false avoids thread affinity.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
            .map_err(|e| format!("CreateMutexW failed: {e}"))?;
        // SAFETY: `GetLastError` inspects error state of the immediately preceding `CreateMutexW`.
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            // SAFETY: Close duplicate handle immediately.
            let _ = unsafe { CloseHandle(handle) };
            return Ok(None);
        }
        Ok(Some(Self { handle }))
    }
}

impl Drop for DaemonInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() && !self.handle.0.is_null() {
            // SAFETY: Owned handle allocated by `CreateMutexW`.
            let _ = unsafe { CloseHandle(self.handle) };
            self.handle = HANDLE::default();
        }
    }
}

struct OwnerSecurityDescriptor {
    sd: PSECURITY_DESCRIPTOR,
}

impl OwnerSecurityDescriptor {
    fn for_current_user() -> Result<Self, String> {
        let mut token = HANDLE::default();
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `token` receives an owned handle.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
            .map_err(|e| format!("OpenProcessToken failed: {e}"))?;

        let token_guard = OwnedWinHandle(token);
        let mut needed = 0u32;
        // SAFETY: Intentional probe query with empty buffer to fetch exact `TOKEN_USER` length.
        let _ = unsafe { GetTokenInformation(token_guard.0, TokenUser, None, 0, &mut needed) };
        if needed < size_of::<TOKEN_USER>() as u32 {
            return Err("GetTokenInformation returned invalid length".to_owned());
        }

        // Allocate aligned u64 words so `TOKEN_USER` pointer alignment is guaranteed.
        let words_len = (needed as usize).div_ceil(size_of::<u64>());
        let mut aligned = vec![0u64; words_len];
        unsafe {
            GetTokenInformation(
                token_guard.0,
                TokenUser,
                Some(aligned.as_mut_ptr().cast::<c_void>()),
                (words_len * size_of::<u64>()) as u32,
                &mut needed,
            )
        }
        .map_err(|e| format!("GetTokenInformation(TokenUser) failed: {e}"))?;

        // SAFETY: `aligned` was populated by `GetTokenInformation(TokenUser)`.
        let token_user = unsafe { &*(aligned.as_ptr().cast::<TOKEN_USER>()) };
        let mut sid_pwstr = PWSTR::null();
        // SAFETY: `User.Sid` points inside `aligned`; `sid_pwstr` is freed below via `LocalFree`.
        unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr) }
            .map_err(|e| format!("ConvertSidToStringSidW failed: {e}"))?;

        // SAFETY: Read NUL-terminated UTF-16 string produced by `ConvertSidToStringSidW`, then free.
        let sid_str = unsafe {
            let s = sid_pwstr.to_string().map_err(|e| format!("SID decode failed: {e}"));
            let _ = LocalFree(Some(HLOCAL(sid_pwstr.0.cast::<c_void>())));
            s
        }?;

        let sddl = format!("D:P(A;;GA;;;{sid_str})");
        let sddl_wide: Vec<u16> = std::ffi::OsStr::new(&sddl)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl_wide` is NUL-terminated; `sd` will be freed in `Drop` via `LocalFree`.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl_wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(|e| format!("ConvertStringSecurityDescriptor failed: {e}"))?;

        Ok(Self { sd })
    }
}

impl Drop for OwnerSecurityDescriptor {
    fn drop(&mut self) {
        if !self.sd.0.is_null() {
            // SAFETY: Allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.sd.0))) };
            self.sd.0 = null_mut();
        }
    }
}

struct OwnedWinHandle(HANDLE);

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: Owned Windows HANDLE.
            let _ = unsafe { CloseHandle(self.0) };
            self.0 = HANDLE::default();
        }
    }
}

/// Accepts one authenticated client connection on `pipe_name` (creating a fresh named pipe
/// instance bound with an owner-only DACL and `PIPE_REJECT_REMOTE_CLIENTS`).
pub fn accept_authenticated_pipe(pipe_name: &str, expected_token: &str) -> io::Result<File> {
    let owner_sd = OwnerSecurityDescriptor::for_current_user().map_err(io::Error::other)?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: owner_sd.sd.0,
        bInheritHandle: false.into(),
    };
    let wide_name: Vec<u16> = std::ffi::OsStr::new(pipe_name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: `wide_name` is NUL-terminated and `sa` remains valid until after `CreateNamedPipeW`.
    let raw_handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide_name.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            16,
            PIPE_BUF_BYTES,
            PIPE_BUF_BYTES,
            0,
            Some(&sa),
        )
    };
    if raw_handle == INVALID_HANDLE_VALUE || raw_handle.0.is_null() {
        return Err(io::Error::last_os_error());
    }

    // Wrap immediately in `OwnedHandle` so early return cannot leak handle.
    // SAFETY: `raw_handle` is a newly created, valid, non-null pipe HANDLE.
    let owned = unsafe { OwnedHandle::from_raw_handle(raw_handle.0) };
    // SAFETY: Valid server pipe instance; blocks until a local client connects (or connects early).
    let conn_res = unsafe { ConnectNamedPipe(raw_handle, None) };
    if let Err(err) = conn_res {
        // SAFETY: `GetLastError` immediately inspects `ConnectNamedPipe`.
        let code = unsafe { GetLastError() };
        if code != ERROR_PIPE_CONNECTED {
            return Err(io::Error::from_raw_os_error(err.code().0));
        }
    }

    let mut file = File::from(owned);
    let auth_bytes = recv_frame_limited(&mut file, MAX_AUTH_LINE_BYTES)?;
    if !constant_time_eq(&auth_bytes, expected_token.as_bytes()) {
        let _ = write_frame(&mut file, b"ERR");
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Named pipe authentication token mismatch",
        ));
    }
    write_frame(&mut file, b"OK")?;
    Ok(file)
}

/// Connects to an existing local server pipe `pipe_name` and performs the constant-time
/// session-token handshake.
pub fn connect_authenticated_pipe(
    pipe_name: &str,
    token: &str,
    timeout: Duration,
) -> io::Result<File> {
    let deadline = Instant::now() + timeout;
    let mut file = loop {
        match OpenOptions::new().read(true).write(true).open(pipe_name) {
            Ok(f) => break f,
            Err(err) => {
                let raw = err.raw_os_error().map(|c| c as u32);
                if (raw == Some(ERROR_PIPE_BUSY.0) || err.kind() == io::ErrorKind::NotFound)
                    && Instant::now() < deadline
                {
                    thread::sleep(Duration::from_millis(12));
                    continue;
                }
                return Err(err);
            }
        }
    };

    write_frame(&mut file, token.as_bytes())?;
    let ack = recv_frame_limited(&mut file, 16)?;
    if ack != b"OK" {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Named pipe server rejected session token",
        ));
    }
    Ok(file)
}

/// Best-effort self-connect used exclusively on daemon shutdown to unblock `ConnectNamedPipe`.
pub fn wake_pipe_for_shutdown(pipe_name: &str) {
    if let Ok(mut f) = OpenOptions::new().read(true).write(true).open(pipe_name) {
        let _ = write_frame(&mut f, b"shutdown-wake");
        let _ = f.flush();
    }
}

/// Writes one `[u32 LE len][payload]` frame atomically to a pipe `File`.
pub fn write_frame(writer: &mut File, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "IPC frame exceeds MAX_FRAME_BYTES",
        ));
    }
    let len_u32 = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "IPC frame length overflow"))?;
    let mut header = len_u32.to_le_bytes().to_vec();
    header.extend_from_slice(payload);
    writer.write_all(&header)?;
    Ok(())
}

/// Reads one length-prefixed `[u32 LE len][payload]` frame from a pipe `File`.
pub fn recv_frame(reader: &mut File) -> io::Result<Vec<u8>> {
    recv_frame_limited(reader, MAX_FRAME_BYTES)
}

fn recv_frame_limited(reader: &mut File, max_len: usize) -> io::Result<Vec<u8>> {
    let mut hdr = [0u8; 4];
    reader.read_exact(&mut hdr)?;
    let len = u32::from_le_bytes(hdr) as usize;
    if len > max_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC frame length {len} exceeds cap {max_len}"),
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok(payload)
}

/// Builds a non-colliding per-process base Win32 pipe path for Win-Flow IPC.
pub fn unique_pipe_base(tag: &str) -> String {
    let pid = std::process::id();
    let suffix = random_hex_token()
        .map(|s| s.chars().take(12).collect::<String>())
        .unwrap_or_else(|_| "fallback".to_owned());
    format!(r"\\.\pipe\winflow-{tag}-{pid}-{suffix}")
}

/// Helper kept public only for null-terminated checks if needed.
#[allow(dead_code)]
fn _assert_null_ptr_unused() -> *const c_void {
    null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_hex_token_generates_distinct_64_hex_chars() {
        let a = random_hex_token().expect("token a");
        let b = random_hex_token().expect("token b");
        assert_eq!(a.len(), 64);
        assert_eq!(b.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn constant_time_eq_compares_strictly() {
        assert!(constant_time_eq(b"secret123", b"secret123"));
        assert!(!constant_time_eq(b"secret123", b"secret124"));
        assert!(!constant_time_eq(b"secret123", b"secret12"));
    }

    #[test]
    fn authenticated_named_pipe_round_trip_and_rejects_bad_token() {
        let pipe = unique_pipe_base("test");
        let token = random_hex_token().expect("token");

        // 1. Valid client succeeds.
        let srv_pipe = pipe.clone();
        let srv_tok = token.clone();
        let server = thread::spawn(move || {
            let mut s = accept_authenticated_pipe(&srv_pipe, &srv_tok).expect("accept valid");
            let msg = recv_frame(&mut s).expect("recv payload");
            write_frame(&mut s, b"pong-from-daemon").expect("write reply");
            msg
        });

        let mut client =
            connect_authenticated_pipe(&pipe, &token, Duration::from_secs(2)).expect("client");
        write_frame(&mut client, b"hello-daemon").expect("send payload");
        let reply = recv_frame(&mut client).expect("recv reply");
        assert_eq!(reply, b"pong-from-daemon");
        assert_eq!(server.join().expect("server"), b"hello-daemon");

        // 2. Forged token is rejected cleanly.
        let srv_pipe2 = pipe.clone();
        let srv_tok2 = token.clone();
        let server2 = thread::spawn(move || accept_authenticated_pipe(&srv_pipe2, &srv_tok2));

        let bad = connect_authenticated_pipe(&pipe, &"0".repeat(64), Duration::from_secs(2));
        assert!(bad.is_err());
        assert!(server2.join().expect("server2").is_err());
    }
}
