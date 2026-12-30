//! The only network destinations are T3's own IPv4 loopback listener and two
//! hard-coded read routes. Never include a body, header or CLI diagnostic in errors.
use super::*;
use std::{
    ffi::c_void,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    ptr,
};
#[cfg_attr(test, allow(unused_imports))]
use windows::{
    Win32::{
        Foundation::CloseHandle, NetworkManagement::IpHelper::*, Networking::WinHttp::*,
        Security::Credentials::*, System::Threading::*,
    },
    core::{PCWSTR, PWSTR, w},
};

const TARGET: PCWSTR = w!("PC map (read only)");
const LABEL: &str = "PC map (read only)";
#[cfg_attr(test, allow(dead_code))]
const MISSING: &str = "PC map sign-in missing or removed. Using the local database.";
const DOWN: &str = "T3 live feed unavailable. Using the local database.";
const REFUSED: &str = "T3 refused this sign-in. Using the local database.";
const CHANGED: &str = "T3 live feed changed. Using the local database.";
const LIMIT: usize = 64 << 20;
pub(super) fn verify_session(home: &Path) -> Read<()> {
    let expiry = Session::load()?.expiry()?;
    if expiry <= now() {
        return Err("PC map sign-in expired. Using the local database.".into());
    }
    let count=rocker::rows(&home.join(".t3/userdata/statev2.sqlite"),c"SELECT count(*) FROM auth_sessions WHERE client_label='PC map (read only)' AND revoked_at IS NULL AND scopes='[\"orchestration:read\"]'").map_err(|_|DOWN)?;
    if count != [vec![Some("1".to_owned())]] {
        return Err("PC map sign-in removed or changed. Using the local database.".into());
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    token: String,
    scopes: Vec<String>,
    client: Client,
    expires_at: String,
}
#[derive(serde::Deserialize)]
struct Client {
    label: String,
}
impl Session {
    fn expiry(&self) -> Read<i64> {
        if self.scopes != ["orchestration:read"]
            || self.client.label != LABEL
            || self.token.is_empty()
            || !self
                .token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Err(REFUSED.into());
        }
        records::date(&self.expires_at)
    }
    /// Tests never touch the saved sign-in.
    #[cfg(test)]
    fn load() -> Read<Self> {
        serde_json::from_str(r#"{"token":"FAKE-REVIEW-TOKEN","scopes":["orchestration:read"],"client":{"label":"PC map (read only)"},"expiresAt":"2036-12-01T00:00:00Z"}"#)
            .map_err(|_| CHANGED.into())
    }
    #[cfg(not(test))]
    fn load() -> Read<Self> {
        let mut p = ptr::null_mut();
        // SAFETY: the OS owns the blob until CredFree. Deserialize only our own record.
        unsafe {
            CredReadW(TARGET, CRED_TYPE_GENERIC, None, &mut p).map_err(|_| MISSING)?;
            let value = if (*p).CredentialBlob.is_null() {
                Err(MISSING.into())
            } else {
                serde_json::from_slice(std::slice::from_raw_parts(
                    (*p).CredentialBlob,
                    (*p).CredentialBlobSize as usize,
                ))
                .map_err(|_| CHANGED.to_owned())
            };
            CredFree(p.cast());
            value
        }
    }
}

#[derive(serde::Deserialize)]
struct Runtime {
    pid: u32,
    port: u16,
    #[serde(rename = "serverVersion")]
    version: String,
}
/// The first version this was checked against, and anything newer. Each message's shape is still checked.
fn known(version: &str) -> bool {
    let n: Option<Vec<u32>> = version
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|p| p.parse().ok())
        .collect();
    n.is_some_and(|n| n.len() == 3 && n >= vec![0, 1, 18])
}
impl Runtime {
    fn local(home: &Path) -> Read<Self> {
        let run: Runtime = serde_json::from_str(
            &file(&home.join(".t3/userdata/server-runtime.json")).map_err(|_| DOWN)?,
        )
        .map_err(|_| CHANGED)?;
        if !known(&run.version) {
            return Err(CHANGED.into());
        }
        run.verify()?;
        Ok(run)
    }
    /// Tests answer from an invented T3 inside the test itself.
    #[cfg(test)]
    fn verify(&self) -> Read<()> {
        let _ = self.pid;
        Ok(())
    }
    #[cfg(not(test))]
    fn verify(&self) -> Read<()> {
        // SAFETY: the process handle grants only image-name queries. The TCP table
        // consists of a count then aligned rows, and the count is bounded below.
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, self.pid)
                .map_err(|_| DOWN)?;
            let mut name = [0u16; 1024];
            let mut len = name.len() as u32;
            let result = QueryFullProcessImageNameW(
                p,
                PROCESS_NAME_WIN32,
                PWSTR(name.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(p);
            result.map_err(|_| DOWN)?;
            let exe = String::from_utf16_lossy(&name[..len as usize]);
            let install = std::env::var_os("LOCALAPPDATA").ok_or(DOWN)?;
            if !["T3 Code (Beta).exe", "T3 Code.exe"].iter().any(|n| {
                Path::new(&install)
                    .join("Programs/t3code")
                    .join(n)
                    .as_os_str()
                    .to_string_lossy()
                    .replace('/', "\\")
                    .eq_ignore_ascii_case(&exe)
            }) {
                return Err(DOWN.into());
            }
            let mut buf = vec![0u32; 32768];
            let mut bytes = (buf.len() * 4) as u32;
            if GetExtendedTcpTable(
                Some(buf.as_mut_ptr().cast()),
                &mut bytes,
                false,
                2,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            ) != 0
            {
                return Err(DOWN.into());
            }
            let rows = buf[1..]
                .chunks_exact(size_of::<MIB_TCPROW_OWNER_PID>() / 4)
                .take(buf[0] as usize);
            for row in rows {
                let row = &*row.as_ptr().cast::<MIB_TCPROW_OWNER_PID>();
                if row.dwOwningPid == self.pid
                    && u16::from_be(row.dwLocalPort as u16) == self.port
                    && matches!(row.dwLocalAddr, 0 | 0x0100007f)
                {
                    return Ok(());
                }
            }
        }
        Err(DOWN.into())
    }
}

// Explicit one-off provisioning. Refresh, reconnect and fallback never call this.
pub fn sign_in_once() -> Read<()> {
    let home = PathBuf::from(std::env::var_os("USERPROFILE").ok_or(DOWN)?);
    Runtime::local(&home)?;
    let dir = home.join(".t3/userdata");
    let db = dir.join("statev2.sqlite");
    let _lock =
        system::lock(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.cache")).map_err(error)?;
    if fs::read_dir(&dir).map_err(error)?.any(|f|f.is_err() || f.unwrap().file_name().to_string_lossy().starts_with(".v2-import-")) ||
 rocker::rows(&db,c"SELECT max(migration_id), (SELECT count(*) FROM auth_sessions WHERE client_label='PC map (read only)') FROM effect_sql_migrations")? != [vec![Some("185".into()),Some("0".into())]] || Session::load().is_ok(){
  return Err("Sign-in already issued or T3 data changed. No action taken.".into())
 }
    let mut result = Command::new(home.join(".t3/bin/t3.cmd"))
        .args([
            "auth",
            "session",
            "issue",
            "--scope",
            "orchestration:read",
            "--label",
            LABEL,
            "--json",
            "--base-dir",
        ])
        .arg(home.join(".t3"))
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| "T3 CLI unavailable")?;
    if !result.status.success() {
        return Err("T3 sign-in failed. Check T3 before retrying.".into());
    }
    let issued: Session = serde_json::from_slice(&result.stdout).map_err(|_| CHANGED)?;
    let expires = issued.expiry()?;
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(TARGET.0.cast_mut()),
        UserName: PWSTR(TARGET.0.cast_mut()),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlob: result.stdout.as_mut_ptr(),
        CredentialBlobSize: result.stdout.len() as u32,
        ..Default::default()
    };
    // SAFETY: the private pipe buffer and both static wide strings live through this call.
    unsafe { CredWriteW(&cred, 0) }
        .map_err(|_| "Windows could not save the sign-in. Remove it in T3.")?;
    result.stdout.fill(0);
    if Session::load()?.expiry()? != expires {
        return Err(REFUSED.into());
    }
    println!(
        "PC map (read only), orchestration:read only, expires {}",
        issued.expires_at
    );
    Ok(())
}

struct Handle(*mut c_void);
impl Handle {
    fn new(p: *mut c_void) -> Read<Self> {
        if p.is_null() {
            Err(DOWN.into())
        } else {
            Ok(Self(p))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}
pub(super) struct Socket {
    ws: std::sync::Arc<Close>,
    _connection: Handle,
    _session: Handle,
}
// The synchronous request and all its handles move together to one reader.
unsafe impl Send for Socket {}
/// The live connection. One thread receives. Any thread may send, one at a time.
pub(super) struct Close {
    ws: std::sync::atomic::AtomicPtr<c_void>,
    sending: std::sync::Mutex<()>,
}
// SAFETY: Windows permits one send beside one receive on a WebSocket, and closing it from another
// thread ends a receive that's waiting. The pointer is taken once, so it's closed once.
unsafe impl Send for Close {}
unsafe impl Sync for Close {}
impl Close {
    /// Hang up without waiting for T3 to say goodbye. A frozen T3 never would.
    pub fn stop(&self) {
        let p = self.ws.swap(ptr::null_mut(), std::sync::atomic::Ordering::SeqCst);
        if !p.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(p);
            }
        }
    }
    fn handle(&self) -> Read<*mut c_void> {
        let p = self.ws.load(std::sync::atomic::Ordering::SeqCst);
        if p.is_null() { Err(DOWN.into()) } else { Ok(p) }
    }
    pub fn send(&self, bytes: &[u8]) -> Read<()> {
        let _one = self.sending.lock().map_err(|_| DOWN)?;
        let ws = self.handle()?;
        if unsafe {
            WinHttpWebSocketSend(ws, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, Some(bytes))
        } == 0
        {
            Ok(())
        } else {
            Err(DOWN.into())
        }
    }
}
impl Drop for Close {
    fn drop(&mut self) {
        self.stop()
    }
}
impl Socket {
    pub fn closer(&self) -> std::sync::Arc<Close> {
        self.ws.clone()
    }
    pub fn connect(home: &Path) -> Read<(Self, Vec<u8>, i64)> {
        verify_session(home)?;
        let credential = Session::load()?;
        let expires = credential.expiry()?;
        if expires <= now() {
            return Err("PC map sign-in expired. Using the local database.".into());
        }
        let runtime = Runtime::local(home)?;
        let mut header: Vec<u16> = "x-t3-orchestration-protocol: 2\r\nAuthorization: Bearer "
            .encode_utf16()
            .chain(credential.token.encode_utf16())
            .chain("\r\n".encode_utf16())
            .collect();
        // SAFETY: synchronous WinHTTP, no proxies, redirects, cookies or automatic
        // authentication. Handles remain alive in child-to-parent drop order.
        unsafe {
            let session = Handle::new(WinHttpOpen(
                w!("PC map"),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ))?;
            WinHttpSetTimeouts(session.0, 1000, 1200, 1500, 5000).map_err(|_| DOWN)?;
            let conn = Handle::new(WinHttpConnect(session.0, w!("127.0.0.1"), runtime.port, 0))?;
            let request = |path, upgrade| -> Read<Handle> {
                runtime.verify()?;
                let h = Handle::new(WinHttpOpenRequest(
                    conn.0,
                    w!("GET"),
                    path,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    ptr::null(),
                    WINHTTP_OPEN_REQUEST_FLAGS(0),
                ))?;
                let flags = WINHTTP_DISABLE_REDIRECTS
                    | WINHTTP_DISABLE_AUTHENTICATION
                    | WINHTTP_DISABLE_COOKIES;
                WinHttpSetOption(
                    Some(h.0),
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    Some(&flags.to_ne_bytes()),
                )
                .map_err(|_| DOWN)?;
                if upgrade {
                    WinHttpSetOption(Some(h.0), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None)
                        .map_err(|_| DOWN)?;
                }
                WinHttpSendRequest(h.0, Some(&header), None, 0, 0, 0).map_err(|_| DOWN)?;
                WinHttpReceiveResponse(h.0, ptr::null_mut()).map_err(|_| DOWN)?;
                let mut status = 0u32;
                WinHttpQueryHeaders(
                    h.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some((&mut status as *mut u32).cast()),
                    &mut 4,
                    ptr::null_mut(),
                )
                .map_err(|_| DOWN)?;
                match (status, upgrade) {
                    (200, false) | (101, true) => Ok(h),
                    (401 | 403, _) => Err(REFUSED.into()),
                    (400 | 404 | 426, _) => Err(format!(
                        "T3 {} protocol refused ({status}). Using the local database.",
                        if upgrade { "WebSocket" } else { "shell" }
                    )),
                    _ => Err(DOWN.into()),
                }
            };
            let h = request(w!("/api/orchestration/shell"), false)?;
            let mut body = Vec::new();
            let mut buf = [0u8; 32768];
            loop {
                let mut n = 0;
                WinHttpReadData(h.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n)
                    .map_err(|_| DOWN)?;
                if n == 0 {
                    break;
                }
                if body.len() + n as usize > LIMIT {
                    return Err(CHANGED.into());
                }
                body.extend_from_slice(&buf[..n as usize]);
            }
            drop(h);
            let req = request(w!("/ws?orchestrationProtocol=2"), true)?;
            header.fill(0);
            let ws = WinHttpWebSocketCompleteUpgrade(req.0, None);
            if ws.is_null() {
                return Err(DOWN.into());
            }
            let socket = Self {
                ws: std::sync::Arc::new(Close {
                    ws: std::sync::atomic::AtomicPtr::new(ws),
                    sending: Default::default(),
                }),
                _connection: conn,
                _session: session,
            };
            Ok((socket, body, expires))
        }
    }
    pub fn send(&self, bytes: &[u8]) -> Read<()> {
        self.ws.send(bytes)
    }
    pub fn receive(&self) -> Read<Vec<u8>> {
        let mut frame = Vec::new();
        let mut buf = [0u8; 32768];
        loop {
            let mut n = 0;
            let mut kind = WINHTTP_WEB_SOCKET_BUFFER_TYPE::default();
            let ws = self.ws.handle()?;
            if unsafe {
                WinHttpWebSocketReceive(
                    ws,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut n,
                    &mut kind,
                )
            } != 0
            {
                return Err(DOWN.into());
            }
            if frame.len() + n as usize > LIMIT {
                return Err(CHANGED.into());
            }
            frame.extend_from_slice(&buf[..n as usize]);
            match kind {
                WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE => return Ok(frame),
                WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE => {}
                _ => return Err(DOWN.into()),
            }
        }
    }
}
