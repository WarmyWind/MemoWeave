//! Bounded native WinHTTP client for E2EE WebDAV / S3-compatible remote backup.
//! Uses Windows Schannel + system root CA store with zero extra crate dependencies.
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{ffi::c_void, ptr, time::Instant};

type HInternet = *mut c_void;

const WINHTTP_ACCESS_TYPE_NO_PROXY: u32 = 1;
const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;
const WINHTTP_ADDREQ_FLAG_REPLACE: u32 = 0x8000_0000;
const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_CUSTOM: u32 = 65535;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access_type: u32,
        proxy: *const u16,
        proxy_bypass: *const u16,
        flags: u32,
    ) -> HInternet;
    fn WinHttpConnect(session: HInternet, server: *const u16, port: u16, reserved: u32) -> HInternet;
    fn WinHttpOpenRequest(
        connect: HInternet,
        verb: *const u16,
        object_name: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept_types: *const *const u16,
        flags: u32,
    ) -> HInternet;
    fn WinHttpSetTimeouts(
        handle: HInternet,
        resolve_ms: i32,
        connect_ms: i32,
        send_ms: i32,
        receive_ms: i32,
    ) -> i32;
    fn WinHttpAddRequestHeaders(
        request: HInternet,
        headers: *const u16,
        headers_len: u32,
        modifiers: u32,
    ) -> i32;
    fn WinHttpSendRequest(
        request: HInternet,
        headers: *const u16,
        headers_len: u32,
        optional: *const c_void,
        optional_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpWriteData(
        request: HInternet,
        buffer: *const c_void,
        to_write: u32,
        written: *mut u32,
    ) -> i32;
    fn WinHttpReceiveResponse(request: HInternet, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        request: HInternet,
        info_level: u32,
        name: *const u16,
        buffer: *mut c_void,
        buffer_len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpQueryDataAvailable(request: HInternet, bytes_available: *mut u32) -> i32;
    fn WinHttpReadData(
        request: HInternet,
        buffer: *mut c_void,
        to_read: u32,
        bytes_read: *mut u32,
    ) -> i32;
    fn WinHttpCloseHandle(handle: HInternet) -> i32;
}

struct HGuard(HInternet);
impl Drop for HGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedEndpoint {
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub is_loopback: bool,
}

pub(crate) fn parse_and_validate_remote_url(raw: &str) -> Result<ParsedEndpoint, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.chars().any(char::is_control) {
        return Err("远程备份地址无效或超出长度限制。".into());
    }
    let (https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("远程备份地址必须以 https:// 开头（本机回环测试允许 http://127.0.0.1 或 http://localhost）。".into());
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_owned()),
        None => (rest, "/".to_owned()),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("远程备份地址不得包含内嵌账号密码，请在下方表单单独填写。".into());
    }
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let end = stripped.find(']').ok_or_else(|| "IPv6 地址格式无效。".to_owned())?;
        let h = &stripped[..end];
        let after = &stripped[end + 1..];
        let p = if let Some(ps) = after.strip_prefix(':') {
            ps.parse::<u16>().map_err(|_| "远程备份端口号无效。".to_owned())?
        } else if after.is_empty() {
            if https { 443 } else { 80 }
        } else {
            return Err("远程备份地址格式无效。".into());
        };
        (h.to_owned(), p)
    } else if let Some(colon) = authority.rfind(':') {
        let h = &authority[..colon];
        let p = authority[colon + 1..]
            .parse::<u16>()
            .map_err(|_| "远程备份端口号无效。".to_owned())?;
        (h.to_owned(), p)
    } else {
        (authority.to_owned(), if https { 443 } else { 80 })
    };
    if host.is_empty() || port == 0 {
        return Err("远程备份主机名或端口无效。".into());
    }
    let lower_host = host.to_ascii_lowercase();
    let is_loopback = matches!(lower_host.as_str(), "127.0.0.1" | "localhost" | "::1");
    if !https && !is_loopback {
        return Err("远程备份地址必须使用 HTTPS 加密连接（仅本机回环地址允许 HTTP）。".into());
    }
    Ok(ParsedEndpoint {
        https,
        host,
        port,
        path,
        is_loopback,
    })
}

fn format_winhttp_error(code: i32) -> String {
    match code {
        12002 => "连接超时，请检查网络或服务端响应。".into(),
        12007 => "无法解析远程主机域名。".into(),
        12029 => "无法连接到远程备份服务，请检查地址与端口。".into(),
        12030 => "连接被远程服务器中断。".into(),
        12175 | 12037 | 12038 | 12044 | 12045 => "HTTPS 证书校验失败，请检查服务端 TLS 配置。".into(),
        other => format!("网络请求失败（错误码 {other}）。"),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_request_with_body(
    method: &str,
    url: &str,
    username: Option<&str>,
    secret: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: i32,
    max_response_bytes: usize,
) -> Result<(u16, u64, Vec<u8>), String> {
    let parsed = parse_and_validate_remote_url(url)?;
    let started = Instant::now();
    let agent = wide("MemoWeave-Backup/1.0");
    let access = if parsed.is_loopback {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };
    let session = HGuard(unsafe { WinHttpOpen(agent.as_ptr(), access, ptr::null(), ptr::null(), 0) });
    if session.0.is_null() {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let host_w = wide(&parsed.host);
    let conn = HGuard(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0) });
    if conn.0.is_null() {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let verb_w = wide(method);
    let path_w = wide(&parsed.path);
    let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { 0 };
    let req = HGuard(unsafe {
        WinHttpOpenRequest(conn.0, verb_w.as_ptr(), path_w.as_ptr(), ptr::null(), ptr::null(), ptr::null(), flags)
    });
    if req.0.is_null() {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    unsafe {
        WinHttpSetTimeouts(req.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
    }
    let mut header_lines = String::new();
    let has_custom_auth = extra_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
    if !has_custom_auth
        && let Some(sec) = secret.filter(|s| !s.is_empty())
    {
        if let Some(user) = username.map(str::trim).filter(|u| !u.is_empty()) {
            let token = STANDARD.encode(format!("{user}:{sec}").as_bytes());
            header_lines.push_str(&format!("Authorization: Basic {token}\r\n"));
        } else {
            header_lines.push_str(&format!("Authorization: Bearer {sec}\r\n"));
        }
    }
    for (k, v) in extra_headers {
        header_lines.push_str(&format!("{k}: {v}\r\n"));
    }
    if !header_lines.is_empty() {
        let hw = wide(&header_lines);
        let ok = unsafe {
            WinHttpAddRequestHeaders(
                req.0,
                hw.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };
        if ok == 0 {
            return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
        }
    }
    let total_len = body.map(|b| b.len()).unwrap_or(0);
    let total_u32 = u32::try_from(total_len).map_err(|_| "备份文件超过单次上传上限。".to_owned())?;
    let sent = unsafe {
        WinHttpSendRequest(req.0, ptr::null(), 0, ptr::null(), 0, total_u32, 0)
    };
    if sent == 0 {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    if let Some(bytes) = body {
        for chunk in bytes.chunks(64 * 1024) {
            let mut offset = 0usize;
            while offset < chunk.len() {
                let mut written = 0u32;
                let ok = unsafe {
                    WinHttpWriteData(
                        req.0,
                        chunk[offset..].as_ptr().cast(),
                        (chunk.len() - offset) as u32,
                        &mut written,
                    )
                };
                if ok == 0 {
                    return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
                }
                if written == 0 {
                    return Err("写入远程备份流时发生中断。".into());
                }
                offset += written as usize;
            }
        }
    }
    let recv = unsafe { WinHttpReceiveResponse(req.0, ptr::null_mut()) };
    if recv == 0 {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let mut status_code = 0u32;
    let mut status_size = std::mem::size_of::<u32>() as u32;
    let q_ok = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&mut status_code as *mut u32).cast(),
            &mut status_size,
            ptr::null_mut(),
        )
    };
    if q_ok == 0 {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let mut resp_body = Vec::new();
    if max_response_bytes > 0 {
        loop {
            let mut avail = 0u32;
            let qd = unsafe { WinHttpQueryDataAvailable(req.0, &mut avail) };
            if qd == 0 {
                return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
            }
            if avail == 0 {
                break;
            }
            let mut remaining = avail as usize;
            while remaining > 0 {
                let to_read = remaining.min(64 * 1024);
                if resp_body.len().saturating_add(to_read) > max_response_bytes {
                    return Err("远程备份响应体积超出安全上限。".into());
                }
                let start_len = resp_body.len();
                resp_body.resize(start_len + to_read, 0);
                let mut read = 0u32;
                let ok = unsafe {
                    WinHttpReadData(req.0, resp_body[start_len..].as_mut_ptr().cast(), to_read as u32, &mut read)
                };
                if ok == 0 {
                    return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
                }
                resp_body.truncate(start_len + read as usize);
                if read == 0 {
                    break;
                }
                remaining = remaining.saturating_sub(read as usize);
            }
        }
    }
    Ok((status_code as u16, started.elapsed().as_millis() as u64, resp_body))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_request(
    method: &str,
    url: &str,
    username: Option<&str>,
    secret: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: i32,
) -> Result<(u16, u64), String> {
    let (code, ms, _) = send_request_with_body(
        method, url, username, secret, extra_headers, body, timeout_ms, 0,
    )?;
    Ok((code, ms))
}

#[derive(Debug, Clone)]
pub(crate) struct ResumableDownloadReceipt {
    pub status_code: u16,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub resumed: bool,
}

fn query_header_string(req: HInternet, info_level: u32, name: Option<&str>) -> Option<String> {
    let name_w = name.map(wide);
    let name_ptr = name_w.as_ref().map_or(ptr::null(), |v| v.as_ptr());
    let mut len = 0u32;
    let _ = unsafe {
        WinHttpQueryHeaders(req, info_level, name_ptr, ptr::null_mut(), &mut len, ptr::null_mut())
    };
    if len == 0 || len > 8192 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 1];
    let mut actual = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(req, info_level, name_ptr, buf.as_mut_ptr().cast(), &mut actual, ptr::null_mut())
    };
    if ok == 0 {
        return None;
    }
    let u16_len = (actual as usize / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..u16_len]).trim_end_matches('\0').trim().to_owned())
}

fn parse_content_range_total(header: &str) -> Option<u64> {
    let slash = header.rfind('/')?;
    let total_str = header[slash + 1..].trim();
    if total_str == "*" { None } else { total_str.parse::<u64>().ok() }
}


pub(crate) const DOWNLOAD_CANCELLED_ERR: &str = "download_cancelled";

fn is_cancelled(cancel: Option<&std::sync::atomic::AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire))
}

pub(crate) fn download_to_part_file_resumable(
    url: &str,
    part_path: &std::path::Path,
    timeout_ms: i32,
    max_total_bytes: u64,
    on_progress: impl FnMut(u64, u64),
) -> Result<ResumableDownloadReceipt, String> {
    download_resumable_file(url, part_path, timeout_ms, max_total_bytes, None, on_progress)
}

pub(crate) fn download_resumable_file(
    url: &str,
    part_path: &std::path::Path,
    timeout_ms: i32,
    max_total_bytes: u64,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<ResumableDownloadReceipt, String> {
    if is_cancelled(cancel) {
        return Err(DOWNLOAD_CANCELLED_ERR.to_owned());
    }
    let parsed = parse_and_validate_remote_url(url)?;
    if let Some(parent) = part_path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建下载暂存目录。".to_owned())?;
    }
    let existing_len = std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
    let receipt = download_attempt(
        &parsed,
        part_path,
        existing_len,
        timeout_ms,
        max_total_bytes,
        cancel,
        &mut on_progress,
    )?;
    if receipt.status_code == 416 && existing_len > 0 && receipt.downloaded_bytes != receipt.total_bytes {
        if is_cancelled(cancel) {
            return Err(DOWNLOAD_CANCELLED_ERR.to_owned());
        }
        let _ = std::fs::remove_file(part_path);
        return download_attempt(&parsed, part_path, 0, timeout_ms, max_total_bytes, cancel, &mut on_progress);
    }
    Ok(receipt)
}

fn download_attempt(
    parsed: &ParsedEndpoint,
    part_path: &std::path::Path,
    existing_len: u64,
    timeout_ms: i32,
    max_total_bytes: u64,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<ResumableDownloadReceipt, String> {
    use std::io::Write;
    let agent = wide("MemoWeave-Updater/1.0");
    let access = if parsed.is_loopback {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };
    let session = HGuard(unsafe { WinHttpOpen(agent.as_ptr(), access, ptr::null(), ptr::null(), 0) });
    if session.0.is_null() {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let host_w = wide(&parsed.host);
    let conn = HGuard(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0) });
    if conn.0.is_null() {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let verb_w = wide("GET");
    let path_w = wide(&parsed.path);
    let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { 0 };
    let req = HGuard(unsafe {
        WinHttpOpenRequest(conn.0, verb_w.as_ptr(), path_w.as_ptr(), ptr::null(), ptr::null(), ptr::null(), flags)
    });
    if req.0.is_null() {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    unsafe { WinHttpSetTimeouts(req.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms) };
    if existing_len > 0 {
        let range_hdr = wide(&format!("Range: bytes={existing_len}-\r\n"));
        let ok = unsafe {
            WinHttpAddRequestHeaders(req.0, range_hdr.as_ptr(), u32::MAX, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE)
        };
        if ok == 0 {
            return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
        }
    }
    if unsafe { WinHttpSendRequest(req.0, ptr::null(), 0, ptr::null(), 0, 0, 0) } == 0
        || unsafe { WinHttpReceiveResponse(req.0, ptr::null_mut()) } == 0
    {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let mut status_code = 0u32;
    let mut status_size = std::mem::size_of::<u32>() as u32;
    if unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&mut status_code as *mut u32).cast(),
            &mut status_size,
            ptr::null_mut(),
        )
    } == 0 {
        return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
    }
    let status = status_code as u16;
    let content_len = query_header_string(req.0, WINHTTP_QUERY_CONTENT_LENGTH, None)
        .and_then(|s| s.parse::<u64>().ok());
    let range_total = query_header_string(req.0, WINHTTP_QUERY_CUSTOM, Some("Content-Range"))
        .and_then(|s| parse_content_range_total(&s));
    if status == 416 && existing_len > 0 {
        if range_total == Some(existing_len) {
            on_progress(existing_len, existing_len);
            return Ok(ResumableDownloadReceipt {
                status_code: 416,
                downloaded_bytes: existing_len,
                total_bytes: existing_len,
                resumed: true,
            });
        }
        return Ok(ResumableDownloadReceipt {
            status_code: 416,
            downloaded_bytes: 0,
            total_bytes: range_total.unwrap_or(1),
            resumed: false,
        });
    }
    let (mut file, mut downloaded, total, resumed) = if status == 206 && existing_len > 0 {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(part_path)
            .map_err(|_| "无法以断点续传方式打开暂存文件。".to_owned())?;
        let tot = range_total.or_else(|| content_len.map(|cl| existing_len.saturating_add(cl))).unwrap_or(0);
        (f, existing_len, tot, true)
    } else if status == 200 {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part_path)
            .map_err(|_| "无法创建下载暂存文件。".to_owned())?;
        (f, 0u64, content_len.unwrap_or(0), false)
    } else {
        return Err(format!("远程下载失败（HTTP {status}）。"));
    };
    if total > max_total_bytes {
        return Err("下载文件体积超出安全上限。".into());
    }
    on_progress(downloaded, total.max(downloaded));
    let chunk_size = if cancel.is_some() { 16 * 1024 } else { 64 * 1024 };
    let mut buf = vec![0u8; chunk_size];
    loop {
        if is_cancelled(cancel) {
            let _ = file.flush();
            return Err(DOWNLOAD_CANCELLED_ERR.to_owned());
        }
        let mut avail = 0u32;
        if unsafe { WinHttpQueryDataAvailable(req.0, &mut avail) } == 0 {
            return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
        }
        if avail == 0 {
            break;
        }
        let mut remaining = avail as usize;
        while remaining > 0 {
            if is_cancelled(cancel) {
                let _ = file.flush();
                return Err(DOWNLOAD_CANCELLED_ERR.to_owned());
            }
            let to_read = remaining.min(buf.len());
            let mut read = 0u32;
            if unsafe { WinHttpReadData(req.0, buf.as_mut_ptr().cast(), to_read as u32, &mut read) } == 0 {
                return Err(format_winhttp_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
            }
            if read == 0 {
                break;
            }
            let n = read as usize;
            downloaded = downloaded.saturating_add(n as u64);
            if downloaded > max_total_bytes {
                return Err("下载文件体积超出安全上限。".into());
            }
            file.write_all(&buf[..n]).map_err(|_| "写入下载暂存文件失败。".to_owned())?;
            if is_cancelled(cancel) {
                let _ = file.flush();
                return Err(DOWNLOAD_CANCELLED_ERR.to_owned());
            }
            on_progress(downloaded, total.max(downloaded));
            remaining = remaining.saturating_sub(n);
        }
    }
    file.flush().map_err(|_| "刷新下载暂存文件失败。".to_owned())?;
    Ok(ResumableDownloadReceipt {
        status_code: status,
        downloaded_bytes: downloaded,
        total_bytes: total.max(downloaded),
        resumed,
    })
}
