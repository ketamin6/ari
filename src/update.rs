// Проверка и загрузка обновлений с GitHub Releases через WinHTTP (TLS системный).

use std::fs::File;
use std::io::Write;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    pub url: String,
}

const REPO: &str = "ketamin6/ari";
const SETUP_PREFIX: &str = "ari-setup-";

pub fn check() -> Option<Update> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = http::get(&url).ok()?;
    parse_release(&body, env!("CARGO_PKG_VERSION"))
}

pub fn download(url: &str, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut file = File::create(path).map_err(|err| err.to_string())?;
    http::get_into(url, |chunk| file.write_all(chunk).map_err(|err| err.to_string()))
}

fn parse_release(body: &[u8], current: &str) -> Option<Update> {
    let json: serde_json::Value = serde_json::from_slice(body).ok()?;
    let tag = json.get("tag_name")?.as_str()?;
    let version = tag.trim_start_matches(['v', 'V']).trim().to_string();
    if !is_newer(&version, current) {
        return None;
    }
    let wanted = format!("{SETUP_PREFIX}{version}.exe").to_ascii_lowercase();
    let mut best: Option<(u8, String)> = None;
    for asset in json.get("assets")?.as_array()? {
        let (Some(name), Some(url)) = (
            asset.get("name").and_then(|v| v.as_str()),
            asset.get("browser_download_url").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".exe") {
            continue;
        }
        let score = if lower == wanted {
            3
        } else if lower.starts_with(SETUP_PREFIX) {
            2
        } else if lower.contains("setup") {
            1
        } else {
            0
        };
        if score > 0 && best.as_ref().map_or(true, |(old, _)| score > *old) {
            best = Some((score, url.to_string()));
        }
    }
    Some(Update {
        version,
        url: best?.1,
    })
}

fn version_parts(value: &str) -> Vec<u64> {
    value
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .unwrap_or(0)
        })
        .collect()
}

fn is_newer(latest: &str, current: &str) -> bool {
    let (a, b) = (version_parts(latest), version_parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

#[cfg(windows)]
mod http {
    use std::ffi::c_void;

    type Handle = *mut c_void;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS: u32 = 2;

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
            connect: Handle,
            verb: *const u16,
            path: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept: *const *const u16,
            flags: u32,
        ) -> Handle;
        fn WinHttpSendRequest(
            request: Handle,
            headers: *const u16,
            headers_len: u32,
            optional: *const c_void,
            optional_len: u32,
            total_len: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: Handle, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            request: Handle,
            info_level: u32,
            name: *const u16,
            buffer: *mut c_void,
            buffer_len: *mut u32,
            index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            request: Handle,
            buffer: *mut c_void,
            to_read: u32,
            read: *mut u32,
        ) -> i32;
        fn WinHttpSetOption(
            handle: Handle,
            option: u32,
            buffer: *const c_void,
            buffer_len: u32,
        ) -> i32;
        fn WinHttpCloseHandle(handle: Handle) -> i32;
    }

    struct Guard(Handle);

    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                if !self.0.is_null() {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn failed(step: &str) -> String {
        format!("{step}: {}", std::io::Error::last_os_error())
    }

    fn open(url: &str) -> Result<(Guard, Guard, Guard), String> {
        let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("unsupported URL".into());
        };
        let host_port = rest.split('/').next().unwrap_or(rest);
        let path = &rest[host_port.len()..];
        let path = if path.is_empty() { "/" } else { path };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((host, port)) => (host, port.parse::<u16>().map_err(|_| "bad port")?),
            None => (host_port, if secure { 443 } else { 80 }),
        };

        let agent = wide("ari-update");
        let session = unsafe { WinHttpOpen(agent.as_ptr(), 0, std::ptr::null(), std::ptr::null(), 0) };
        if session.is_null() {
            return Err(failed("WinHttpOpen"));
        }
        let session = Guard(session);
        let host_w = wide(host);
        let connect = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
        if connect.is_null() {
            return Err(failed("WinHttpConnect"));
        }
        let connect = Guard(connect);
        let verb = wide("GET");
        let path_w = wide(path);
        let request = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                if secure { WINHTTP_FLAG_SECURE } else { 0 },
            )
        };
        if request.is_null() {
            return Err(failed("WinHttpOpenRequest"));
        }
        let request = Guard(request);
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                &policy as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
        let headers = wide("User-Agent: ari-update\r\nAccept: application/vnd.github+json\r\n");
        let sent = unsafe {
            WinHttpSendRequest(
                request.0,
                headers.as_ptr(),
                u32::MAX,
                std::ptr::null(),
                0,
                0,
                0,
            )
        };
        if sent == 0 {
            return Err(failed("WinHttpSendRequest"));
        }
        if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
            return Err(failed("WinHttpReceiveResponse"));
        }
        let mut status = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut status as *mut u32 as *mut c_void,
                &mut size,
                std::ptr::null_mut(),
            );
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        Ok((session, connect, request))
    }

    fn read_into(
        request: Handle,
        mut sink: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            let ok = unsafe {
                WinHttpReadData(
                    request,
                    buffer.as_mut_ptr() as *mut c_void,
                    buffer.len() as u32,
                    &mut read,
                )
            };
            if ok == 0 {
                return Err(failed("WinHttpReadData"));
            }
            if read == 0 {
                return Ok(());
            }
            sink(&buffer[..read as usize])?;
        }
    }

    pub fn get(url: &str) -> Result<Vec<u8>, String> {
        let mut body = Vec::new();
        get_into(url, |chunk| {
            body.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(body)
    }

    pub fn get_into(
        url: &str,
        sink: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        let (_session, _connect, request) = open(url)?;
        // держим сессию и соединение живыми до конца чтения
        read_into(request.0, sink)
    }
}

#[cfg(not(windows))]
mod http {
    pub fn get(_url: &str) -> Result<Vec<u8>, String> {
        Err("unsupported".into())
    }

    pub fn get_into(
        _url: &str,
        _sink: impl FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        Err("unsupported".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.6.6", "0.6.5"));
        assert!(is_newer("v0.7", "0.6.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.6.5", "0.6.5"));
        assert!(!is_newer("0.6.4", "0.6.5"));
        assert!(!is_newer("0.6.6-beta", "0.6.6-beta"));
    }

    #[test]
    fn picks_setup_asset() {
        let body = br#"{
            "tag_name": "v0.6.6",
            "assets": [
                {"name": "ari-0.6.6-win64.zip", "browser_download_url": "https://x/a.zip"},
                {"name": "ari-setup-0.6.6.exe", "browser_download_url": "https://x/ari-setup-0.6.6.exe"}
            ]
        }"#;
        let update = parse_release(body, "0.6.5").expect("update");
        assert_eq!(update.version, "0.6.6");
        assert_eq!(update.url, "https://x/ari-setup-0.6.6.exe");
        assert!(parse_release(body, "0.6.6").is_none());
        assert!(parse_release(br#"{"tag_name":"v0.6.6","assets":[]}"#, "0.6.5").is_none());
    }
}
