//! HTTP for the updater: WinHTTP, which uses the system proxy settings.
//!
//! Redirects are followed by hand. GitHub's release URLs answer with two hops,
//! and the final status is what decides whether a release asset exists.

use std::path::Path;

type Handle = isize;

const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_LOCATION: u32 = 33;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
const WINHTTP_NO_PROXY_NAME: *const u16 = std::ptr::null();
const WINHTTP_NO_REFERER: *const u16 = std::ptr::null();
const WINHTTP_DEFAULT_ACCEPT_TYPES: *const u16 = std::ptr::null();
const WINHTTP_NO_ADDITIONAL_HEADERS: *const u16 = std::ptr::null();

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access_type: u32,
        proxy: *const u16,
        bypass: *const u16,
        flags: u32,
    ) -> Handle;
    fn WinHttpConnect(session: Handle, host: *const u16, port: u16, reserved: u32) -> Handle;
    fn WinHttpOpenRequest(
        connection: Handle,
        verb: *const u16,
        path: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept_types: *const u16,
        flags: u32,
    ) -> Handle;
    fn WinHttpSendRequest(
        request: Handle,
        headers: *const u16,
        headers_len: u32,
        optional: *const (),
        optional_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: Handle, reserved: *const ()) -> i32;
    fn WinHttpQueryHeaders(
        request: Handle,
        info_level: u32,
        name: *const u16,
        buffer: *mut (),
        buffer_len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpQueryDataAvailable(request: Handle, available: *mut u32) -> i32;
    fn WinHttpReadData(request: Handle, buffer: *mut u8, to_read: u32, read: *mut u32) -> i32;
    fn WinHttpSetTimeouts(handle: Handle, resolve: i32, connect: i32, send: i32, receive: i32)
        -> i32;
    fn WinHttpCloseHandle(handle: Handle) -> i32;
}

/// A WinHTTP handle, closed on drop.
struct Owned(Handle);

impl Owned {
    fn new(handle: Handle, what: &'static str) -> Result<Self, String> {
        if handle == 0 {
            return Err(format!("WinHTTP could not open {what}"));
        }
        let _ = what;
        Ok(Self(handle))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle came from WinHTTP and is closed once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A URL split into what WinHTTP needs.
#[derive(Debug, PartialEq, Eq)]
struct Url {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Url, String> {
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!("'{url}' is not an http or https address"));
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => (
            host.to_string(),
            port.parse().map_err(|_| "bad port".to_string())?,
        ),
        _ => (authority.to_string(), if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(format!("'{url}' has no host"));
    }
    Ok(Url { secure, host, port, path: path.to_string() })
}

/// What a finished request produced.
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// GET `url`, following redirects. `on_progress(bytes, total)` runs as the body
/// arrives; `total` is `None` because WinHTTP is not asked for a length (the
/// manifest carries the size instead).
pub fn get(
    url: &str,
    timeout_ms: i32,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<Response, String> {
    let mut current = url.to_string();
    for _ in 0..10 {
        let parsed = parse_url(&current)?;
        let agent = wide("nui-shell-update/1");
        // SAFETY: every handle below is closed by `Owned`.
        let session = unsafe {
            Owned::new(
                WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    WINHTTP_NO_PROXY_NAME,
                    std::ptr::null(),
                    0,
                ),
                "a session",
            )?
        };
        // SAFETY: `session` is valid for these calls.
        unsafe {
            WinHttpSetTimeouts(session.0, 5_000, 5_000, 10_000, timeout_ms);
        }
        let host = wide(&parsed.host);
        // SAFETY: `session` is valid; `host` is null-terminated.
        let connection = unsafe {
            Owned::new(WinHttpConnect(session.0, host.as_ptr(), parsed.port, 0), "a connection")?
        };
        let verb = wide("GET");
        let path = wide(&parsed.path);
        // SAFETY: handles and strings are valid for the call.
        let request = unsafe {
            Owned::new(
                WinHttpOpenRequest(
                    connection.0,
                    verb.as_ptr(),
                    path.as_ptr(),
                    std::ptr::null(),
                    WINHTTP_NO_REFERER,
                    WINHTTP_DEFAULT_ACCEPT_TYPES,
                    if parsed.secure { WINHTTP_FLAG_SECURE } else { 0 },
                ),
                "a request",
            )?
        };
        // SAFETY: the request handle is valid.
        let sent = unsafe {
            WinHttpSendRequest(
                request.0,
                WINHTTP_NO_ADDITIONAL_HEADERS,
                0,
                std::ptr::null(),
                0,
                0,
                0,
            )
        } != 0;
        if !sent {
            return Err(format!("cannot reach {}", parsed.host));
        }
        // SAFETY: the request handle is valid.
        if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null()) } == 0 {
            return Err(format!("no response from {}", parsed.host));
        }
        let status = status_of(request.0)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = header_of(request.0, WINHTTP_QUERY_LOCATION)?
                .ok_or_else(|| format!("{} redirects without saying where", parsed.host))?;
            current = if location.starts_with("http") {
                location
            } else if location.starts_with('/') {
                format!(
                    "{}://{}{}",
                    if parsed.secure { "https" } else { "http" },
                    parsed.host,
                    location
                )
            } else {
                return Err(format!("unexpected redirect target '{location}'"));
            };
            continue;
        }
        let body = read_body(request.0, &mut on_progress)?;
        return Ok(Response { status, body });
    }
    Err("too many redirects".to_string())
}

fn status_of(request: Handle) -> Result<u16, String> {
    let mut status = 0u32;
    let mut len = 4u32;
    // SAFETY: `status` is a DWORD and `len` says so.
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut (),
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err("cannot read the response status".to_string());
    }
    Ok(status as u16)
}

fn header_of(request: Handle, which: u32) -> Result<Option<String>, String> {
    let mut len = 0u32;
    // SAFETY: a size query with a null buffer.
    unsafe {
        WinHttpQueryHeaders(
            request,
            which,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
        );
    }
    if len == 0 {
        return Ok(None);
    }
    let mut buffer = vec![0u16; (len as usize / 2) + 1];
    // SAFETY: `buffer` has at least `len` bytes of room.
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            which,
            std::ptr::null(),
            buffer.as_mut_ptr() as *mut (),
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Ok(None);
    }
    while buffer.last() == Some(&0) {
        buffer.pop();
    }
    Ok(Some(String::from_utf16_lossy(&buffer)))
}

fn read_body(
    request: Handle,
    on_progress: &mut impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let mut available = 0u32;
        // SAFETY: the request handle is valid; `available` is a DWORD out.
        if unsafe { WinHttpQueryDataAvailable(request, &mut available) } == 0 {
            return Err("the download stalled".to_string());
        }
        if available == 0 {
            break;
        }
        let to_read = available.min(chunk.len() as u32);
        let mut read = 0u32;
        // SAFETY: `chunk` has room for `to_read` bytes.
        if unsafe { WinHttpReadData(request, chunk.as_mut_ptr(), to_read, &mut read) } == 0 {
            return Err("the download broke off".to_string());
        }
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read as usize]);
        on_progress(body.len() as u64, None);
    }
    Ok(body)
}

/// Download `url` to `dest`. Returns the byte count.
pub fn download(
    url: &str,
    dest: &Path,
    timeout_ms: i32,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<u64, String> {
    let response = get(url, timeout_ms, |done, total| on_progress(done, total))?;
    if response.status != 200 {
        return Err(format!("the server answered {}", response.status));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(dest, &response.body)
        .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
    Ok(response.body.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_split_into_what_winhttp_needs() {
        let u = parse_url("https://github.com/a/b/releases/latest/download/latest.json").unwrap();
        assert!(u.secure);
        assert_eq!(u.host, "github.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.path, "/a/b/releases/latest/download/latest.json");

        let u = parse_url("http://example.com").unwrap();
        assert!(!u.secure);
        assert_eq!(u.port, 80);
        assert_eq!(u.path, "/");

        let u = parse_url("https://example.com:8443/x?y=1").unwrap();
        assert_eq!(u.port, 8443);
        assert_eq!(u.path, "/x?y=1");

        assert!(parse_url("ftp://x").is_err());
        assert!(parse_url("https:///nohost").is_err());
    }
}
