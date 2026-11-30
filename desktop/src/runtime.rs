//! Owns the local backend: first-run preparation, the Python process, its connection and its shutdown.
use crate::bootstrap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

struct ChildJob(windows_sys::Win32::Foundation::HANDLE);
unsafe impl Send for ChildJob {}
impl ChildJob {
    fn new() -> std::io::Result<Self> {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                windows_sys::Win32::Foundation::CloseHandle(handle);
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self(handle))
        }
    }
    fn attach(&self, child: &Child) -> std::io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        unsafe {
            if windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(
                self.0,
                child.as_raw_handle() as _,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}
impl Drop for ChildJob {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[derive(Clone)]
pub struct Connection {
    pub base_url: String,
    pub token: String,
}

#[derive(Default)]
pub struct Runtime {
    connection: Mutex<Option<Connection>>,
    error: Mutex<Option<String>>,
    children: Mutex<Vec<Child>>,
    closing: AtomicBool,
    job: Mutex<Option<ChildJob>>,
    pub bootstrap: bootstrap::Bootstrap,
}

fn root() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(executable
        .parent()
        .ok_or("The MacBot folder could not be found.")?
        .to_path_buf())
}

fn portable(root: &Path) -> bool {
    root.join("portable.marker").is_file()
}

/// The workspace folder: `Data` beside a portable build, the same per-user folder Tauri used otherwise.
pub fn data_directory() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("MACBOT_DATA_DIR") {
        return Ok(PathBuf::from(path));
    }
    let root = root()?;
    if portable(&root) {
        return Ok(root.join("Data"));
    }
    let local = std::env::var_os("LOCALAPPDATA").ok_or("The Windows local app data folder is missing.")?;
    Ok(PathBuf::from(local).join("app.macbot.desktop"))
}

/// Holds a named mutex for this workspace folder; `None` means another MacBot already uses it.
pub struct Instance(windows_sys::Win32::Foundation::HANDLE);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
fn loopback(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "http"
            && url.username().is_empty()
            && url.password().is_none()
            && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
    })
}

/// The mutex name for a workspace folder; every spelling of one folder (relative, `\.`, case) gives the same name.
fn lock_name(folder: &Path) -> String {
    use sha2::{Digest, Sha256};
    let folder = fs::create_dir_all(folder).and_then(|_| fs::canonicalize(folder)).unwrap_or_else(|_| folder.to_path_buf());
    let digest = Sha256::digest(folder.to_string_lossy().to_lowercase().as_bytes());
    format!("Local\\MacBot-{:x}", digest)[..30].to_string()
}

pub fn single_instance() -> Option<Instance> {
    let folder = data_directory().unwrap_or_default();
    let name: Vec<u16> = lock_name(&folder).encode_utf16().chain(Some(0)).collect();
    // The holder of the lock leaves its process id in the workspace, so a second launch knows whose window to raise.
    let owner = folder.join("instance.pid");
    unsafe {
        let handle = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return None;
        }
        if windows_sys::Win32::Foundation::GetLastError() == windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS {
            windows_sys::Win32::Foundation::CloseHandle(handle);
            show_running(fs::read_to_string(&owner).ok().and_then(|text| text.trim().parse().ok()));
            return None;
        }
        fs::write(&owner, std::process::id().to_string()).ok();
        Some(Instance(handle))
    }
}

/// The processes listening on this IPv4 TCP port, from Windows' own table.
fn listening_pids(port: u16) -> Vec<u32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    };
    const AF_INET: u32 = 2;
    // The table grows between the size query and the read when a socket opens; retry with the new size.
    for _ in 0..4 {
        let mut size = 0u32;
        unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        // u32 elements keep the buffer aligned for the table's u32 fields.
        let mut buffer = vec![0u32; (size as usize).div_ceil(4).max(1)];
        let status =
            unsafe { GetExtendedTcpTable(buffer.as_mut_ptr().cast(), &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if status != 0 {
            continue;
        }
        // Layout: an entry count, then the rows.
        let count = buffer[0] as usize;
        let rows = unsafe { std::slice::from_raw_parts(buffer.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(), count) };
        return rows
            .iter()
            .filter(|row| u16::from_be(row.dwLocalPort as u16) == port)
            .map(|row| row.dwOwningPid)
            .collect();
    }
    Vec::new()
}

/// Brings the open MacBot window forward on a second launch: the window of the process that holds this workspace
/// (its id from `instance.pid`). A holder that is a running MacBot (any copy) but has no window yet gets nothing,
/// rather than another workspace's window. Only when the file is missing or names no running MacBot, the only window
/// of this same executable.
fn show_running(pid: Option<u32>) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    // GPUI's window class with the MacBot title (not Zed, which shares the class).
    let (class, title) = (wide("Zed::Window"), wide("MacBot"));
    let exe = std::env::current_exe().unwrap_or_default();
    // The executable path of a running process, or None when it has exited or can't be read.
    let image = |process_id: u32| unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id);
        if process.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut length) != 0;
        CloseHandle(process);
        named.then(|| PathBuf::from(String::from_utf16_lossy(&path[..length as usize])))
    };
    let same_exe = |process_id: u32| image(process_id).is_some_and(|path| path.as_os_str().eq_ignore_ascii_case(exe.as_os_str()));
    let any_copy = |process_id: u32| {
        image(process_id).is_some_and(|path| path.file_name().zip(exe.file_name()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)))
    };
    unsafe {
        let mut windows = Vec::new();
        let mut window = std::ptr::null_mut();
        loop {
            window = FindWindowExW(std::ptr::null_mut(), window, class.as_ptr(), title.as_ptr());
            if window.is_null() {
                break;
            }
            let mut owner = 0;
            GetWindowThreadProcessId(window, &mut owner);
            windows.push((window, owner));
        }
        let chosen = match windows.iter().find(|(_, owner)| Some(*owner) == pid) {
            Some(&(window, _)) => Some(window),
            // The holder is alive but still opening its window.
            None if pid.is_some_and(|pid| any_copy(pid)) => None,
            None => {
                let ours: Vec<_> = windows.iter().filter(|(_, owner)| same_exe(*owner)).collect();
                (ours.len() == 1).then(|| ours[0].0)
            }
        };
        let Some(window) = chosen else { return };
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
}

impl Runtime {
    fn register_child(&self, mut child: Child) -> Result<(), String> {
        let mut children = self.children.lock().map_err(|e| e.to_string())?;
        let attach = || -> Result<(), String> {
            if self.closing.load(Ordering::Acquire) {
                return Err("Startup cancelled".into());
            }
            let mut job = self.job.lock().map_err(|e| e.to_string())?;
            if job.is_none() {
                *job = Some(ChildJob::new().map_err(|e| e.to_string())?);
            }
            job.as_ref()
                .unwrap()
                .attach(&child)
                .map_err(|e| e.to_string())
        };
        if let Err(error) = attach() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        children.push(child);
        Ok(())
    }

    /// Waits up to a minute for the backend; call it from a background thread.
    pub fn connection(&self) -> Result<Connection, String> {
        for _ in 0..240 {
            if let Some(value) = self.connection.lock().map_err(|e| e.to_string())?.clone() {
                return Ok(value);
            }
            if let Some(error) = self.error.lock().map_err(|e| e.to_string())?.clone() {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err("The local workspace could not start. Check your MacBot logs.".into())
    }

    fn start_backend(&self) -> Result<Connection, String> {
        // Development launcher override; it may only point at this PC, since the token and chats travel in plain HTTP.
        if let Ok(token) = std::env::var("MACBOT_TOKEN") {
            let base_url = std::env::var("MACBOT_API_URL").unwrap_or("http://127.0.0.1:8765/api".into());
            if !loopback(&base_url) {
                return Err("MACBOT_API_URL must point at http://127.0.0.1 or http://localhost.".into());
            }
            return Ok(Connection { base_url, token });
        }
        let root = root()?;
        let portable = portable(&root);
        let directory = data_directory()?;
        for folder in ["uploads", "artifacts", "models", "qdrant", "logs", "cache"] {
            fs::create_dir_all(directory.join(folder)).map_err(|e| e.to_string())?;
        }
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| e.to_string())?;
        // The backend binds a free port itself and writes it here, so no other program can take it in between.
        let port_file = directory.join("logs/backend.port");
        match fs::remove_file(&port_file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("MacBot could not reset {} ({error}). Close other copies of MacBot and try again.", port_file.display()))
            }
            _ => {}
        }
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let logfile = fs::File::create(directory.join("logs/backend.log")).map_err(|e| e.to_string())?;
        let python = root.join("runtime/python/python.exe");
        let mut command = Command::new(if portable { python.clone() } else { root.join("macbot-backend.exe") });
        let existing_hf = std::env::var_os("HF_HUB_CACHE").or_else(|| {
            std::env::var_os("HF_HOME").map(|path| PathBuf::from(path).join("hub").into_os_string())
        });
        if let Some(cache) = existing_hf {
            command.env("MACBOT_EXISTING_HF_CACHE", cache);
        }
        if portable {
            command.arg(root.join("runtime/python/app/desktop_entry.py"));
            command.env("PYTHONHOME", python.parent().unwrap());
            command.env("MACBOT_PORTABLE", "1");
        }
        command
            .arg("--port-file")
            .arg(&port_file)
            .arg("--parent-watch")
            .env("MACBOT_TOKEN", &token)
            .env("MACBOT_DATA_DIR", &directory)
            .env("HF_HOME", directory.join("cache/huggingface"))
            .env("HF_HUB_CACHE", directory.join("cache/huggingface/hub"))
            .env("HF_ASSETS_CACHE", directory.join("cache/huggingface/assets"))
            .env("HF_XET_CACHE", directory.join("cache/huggingface/xet"))
            .env("HF_HUB_DISABLE_SYMLINKS_WARNING", "1")
            .env("HF_HUB_DISABLE_TELEMETRY", "1")
            .env("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
            .env("DO_NOT_TRACK", "1")
            .env("TOKENIZERS_PARALLELISM", "false")
            .stdin(Stdio::piped())
            .stdout(logfile.try_clone().map_err(|e| e.to_string())?)
            .stderr(logfile);
        let child = spawn_hidden(&mut command).map_err(|e| format!("The local workspace could not start: {e}"))?;
        let pid = child.id();
        self.register_child(child)?;
        let start = Instant::now();
        // Cold initialization of the local AI libraries exceeded 55 seconds during native QA.
        while start.elapsed() < Duration::from_secs(180) {
            if self.closing.load(Ordering::Acquire) {
                return Err("Startup cancelled".into());
            }
            // Fail fast when the backend exits during startup instead of waiting out the timeout.
            let exited = self
                .children
                .lock()
                .map_err(|e| e.to_string())?
                .iter_mut()
                .find(|child| child.id() == pid)
                .and_then(|child| child.try_wait().ok().flatten());
            if let Some(status) = exited {
                return Err(format!(
                    "The local workspace stopped during startup ({status}). Check {}",
                    directory.join("logs/backend.log").display()
                ));
            }
            // Read on every try (the file is renamed into place whole), and send the token only to a port the backend
            // this app started holds alone: a file planted by another program can't redirect it.
            let port = fs::read_to_string(&port_file).ok().and_then(|text| text.trim().parse::<u16>().ok());
            if let Some(port) = port.filter(|&port| listening_pids(port) == [pid]) {
                let base_url = format!("http://127.0.0.1:{port}/api");
                if client.get(format!("{base_url}/health")).bearer_auth(&token).send().is_ok_and(|r| r.status().is_success()) {
                    return Ok(Connection { base_url, token });
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(format!(
            "The local workspace did not respond. Check {}",
            directory.join("logs/backend.log").display()
        ))
    }

    fn stop_owned(&self) {
        if let Ok(mut children) = self.children.lock() {
            for child in children.iter_mut().rev() {
                if let Some(mut input) = child.stdin.take() {
                    let _ = input.write_all(b"shutdown\n");
                }
                for _ in 0..20 {
                    if child.try_wait().ok().flatten().is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                }
                for _ in 0..20 {
                    if child.try_wait().ok().flatten().is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            children.clear();
        }
        if let Ok(mut job) = self.job.lock() {
            job.take();
        }
    }

    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        self.bootstrap.stop.store(true, Ordering::Release);
        self.stop_owned();
    }

    pub fn pause(&self) {
        self.bootstrap.stop.store(true, Ordering::Release);
    }

    fn run_preparation(&self, data: &Path, command: &mut Command) -> Result<(), String> {
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(data.join("logs/preparation.log"))
            .map_err(|e| e.to_string())?;
        command
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log);
        let child = spawn_hidden(command).map_err(|e| e.to_string())?;
        let pid = child.id();
        self.register_child(child)?;
        let started = Instant::now();
        loop {
            let interrupted =
                self.bootstrap.stop.load(Ordering::Acquire) || self.closing.load(Ordering::Acquire);
            let mut children = self.children.lock().map_err(|e| e.to_string())?;
            let child = children
                .iter_mut()
                .find(|child| child.id() == pid)
                .ok_or("Preparation process closed")?;
            if interrupted || started.elapsed() > Duration::from_secs(3600) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if interrupted {
                    "paused".into()
                } else {
                    "Preparation took too long. Retry to reuse completed downloads.".into()
                });
            }
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "Preparation failed. Retry, or check {} for details.",
                        data.join("logs/preparation.log").display()
                    ))
                };
            }
            drop(children);
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

fn spawn_hidden(command: &mut Command) -> std::io::Result<Child> {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x08000000);
    command.spawn()
}

/// Prepares engines when needed, then starts the backend, on a background thread.
pub fn begin_startup(runtime: &Arc<Runtime>) {
    let state = &runtime.bootstrap;
    if state.progress.lock().unwrap().status == "ready"
        || runtime.closing.load(Ordering::Acquire)
        || state.active.swap(true, Ordering::AcqRel)
    {
        return;
    }
    state.stop.store(false, Ordering::Release);
    *runtime.error.lock().unwrap() = None;
    let runtime = runtime.clone();
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let root = root()?;
            if portable(&root) {
                let data = data_directory()?;
                bootstrap::ensure(&root, &data, &runtime.bootstrap, &mut |command| {
                    runtime.run_preparation(&data, command)
                })?;
            }
            runtime.bootstrap.phase("starting", 0, 0, "");
            runtime.stop_owned();
            *runtime.error.lock().unwrap() = None;
            let value = runtime.start_backend()?;
            *runtime.connection.lock().unwrap() = Some(value);
            Ok(())
        })();
        let state = &runtime.bootstrap;
        let previous = state.progress.lock().unwrap().clone();
        if let Err(error) = &result {
            if error != "paused" {
                // Waiting requests report the real cause instead of a generic timeout.
                *runtime.error.lock().unwrap() = Some(error.clone());
            }
        }
        // Clear `active` before publishing the final phase so a Resume clicked right after is not dropped.
        state.active.store(false, Ordering::Release);
        match result {
            Ok(()) => state.phase("ready", previous.total, previous.total, ""),
            Err(error) if error == "paused" => state.phase("paused", previous.completed, previous.total, ""),
            Err(error) => state.phase("failed", previous.completed, previous.total, &error),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{listening_pids, lock_name, loopback};

    #[test]
    fn a_port_belongs_to_the_process_listening_on_it() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(listening_pids(port), [std::process::id()]);
        drop(listener);
        assert!(listening_pids(port).is_empty());
    }

    #[test]
    fn one_workspace_folder_has_one_lock_whatever_its_spelling() {
        let folder = std::env::temp_dir().join(format!("macbot-lock-{}", std::process::id()));
        let name = lock_name(&folder);
        assert_eq!(lock_name(&folder.join(".")), name);
        assert_eq!(lock_name(std::path::Path::new(&folder.to_string_lossy().to_uppercase())), name);
        assert_ne!(lock_name(&folder.join("other")), name);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_development_override_only_reaches_this_pc() {
        assert!(loopback("http://127.0.0.1:8765/api") && loopback("http://localhost:9000/api"));
        assert!(!loopback("http://example.com/api") && !loopback("http://127.0.0.1.example.com/api"));
        assert!(!loopback("http://127.0.0.1:8765@attacker.example/api") && !loopback("https://localhost:9000/api"));
    }
}
