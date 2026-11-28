//! Client for MethodManager 4's remote API: plain TCP with one JSON object
//! each way per connection, as Dynamic Devices documents it in "MethodManager
//! 4 Raw TCP/IP Socket Communication API" (Dec 2022). MM4's TCP server has to
//! be switched on (default port 47000).
//!
//! Reading state needs nothing; commands that change things (start, stop,
//! set a variable, initialize hardware, clear errors) send MM4's remote
//! password, and MM4 checks its own preconditions (workspace loaded, devices
//! ready, execution mode, user level "User", the method's "User Permission
//! Level" flag, E-stop not engaged).

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde::Serialize;
use serde_json::Value as Json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// MM4's default server port.
pub const DEFAULT_PORT: u16 = 47000;
/// Largest reply or notification accepted.
const MAX_MESSAGE: usize = 1 << 20;

/// The commands, numbered as MM4 numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    StartMethod = 1,
    StopMethod = 2,
    GetMethodState = 3,
    GetLastMethodResult = 4,
    GetApplicationState = 5,
    SetVariable = 6,
    GetVariable = 7,
    VariableWatch = 8,
    MethodWatch = 9,
    GetInput = 10,
    QueryWorktablePlate = 11,
    QueryWorktableBarcode = 12,
    QueryWorktableLocation = 13,
    InitializeHardware = 14,
    ConnectHardware = 15,
    ClearErrors = 16,
}

/// MM4's answer codes (`MM4RemoteError`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mm4Error {
    Ok,
    NoWorkspace,
    ApplicationBlocked,
    EStopEngaged,
    PermissionLevelNotUser,
    MethodPermissionLevelNotUser,
    DevicesNotReady,
    NotExecutionMode,
    MethodAlreadyRunning,
    UnknownVariable,
    VariableIsReadOnly,
    UnknownDevice,
    UnknownWorktable,
    UnknownQuery,
    UnknownInput,
    UnknownMethod,
    RemoteControlPswdNotValid,
    NoMethodRunning,
    BadCommandFormat,
    ApplicationError,
    ClientSideError,
    SubMethodOnly,
    Other(i64),
}

const ERRORS: [(Mm4Error, &str, &str); 22] = [
    (Mm4Error::Ok, "OK", "done"),
    (
        Mm4Error::NoWorkspace,
        "NoWorkspace",
        "MM4 has no workspace loaded",
    ),
    (
        Mm4Error::ApplicationBlocked,
        "ApplicationBlocked",
        "MM4 is busy with something that blocks the server (often a dialog waiting for someone)",
    ),
    (
        Mm4Error::EStopEngaged,
        "EStopEngaged",
        "the emergency stop is engaged",
    ),
    (
        Mm4Error::PermissionLevelNotUser,
        "PermissionLevelNotUser",
        "MM4's user level isn't 'User', which remote commands need",
    ),
    (
        Mm4Error::MethodPermissionLevelNotUser,
        "MethodPermissionLevelNotUser",
        "the method's 'User Permission Level' flag isn't set",
    ),
    (
        Mm4Error::DevicesNotReady,
        "DevicesNotReady",
        "the workspace's devices aren't initialized",
    ),
    (
        Mm4Error::NotExecutionMode,
        "NotExecutionMode",
        "MM4 is in Test mode, not execution mode",
    ),
    (
        Mm4Error::MethodAlreadyRunning,
        "MethodAlreadyRunning",
        "a method is already running",
    ),
    (
        Mm4Error::UnknownVariable,
        "UnknownVariable",
        "MM4 doesn't know that variable",
    ),
    (
        Mm4Error::VariableIsReadOnly,
        "VariableIsReadOnly",
        "that variable is read-only",
    ),
    (
        Mm4Error::UnknownDevice,
        "UnknownDevice",
        "MM4 doesn't know that device",
    ),
    (
        Mm4Error::UnknownWorktable,
        "UnknownWorktable",
        "MM4 doesn't know that worktable",
    ),
    (
        Mm4Error::UnknownQuery,
        "UnknownQuery",
        "MM4 doesn't know that query",
    ),
    (
        Mm4Error::UnknownInput,
        "UnknownInput",
        "MM4 doesn't know that input",
    ),
    (
        Mm4Error::UnknownMethod,
        "UnknownMethod",
        "MM4 couldn't find that method",
    ),
    (
        Mm4Error::RemoteControlPswdNotValid,
        "RemoteControlPswdNotValid",
        "the remote password is wrong",
    ),
    (
        Mm4Error::NoMethodRunning,
        "NoMethodRunning",
        "no method is running",
    ),
    (
        Mm4Error::BadCommandFormat,
        "BadCommandFormat",
        "MM4 didn't understand the command",
    ),
    (
        Mm4Error::ApplicationError,
        "ApplicationError",
        "MM4 hit an error answering",
    ),
    (
        Mm4Error::ClientSideError,
        "ClientSideError",
        "couldn't reach MM4",
    ),
    (
        Mm4Error::SubMethodOnly,
        "SubMethodOnly",
        "that method only runs as a sub-method",
    ),
];

impl Mm4Error {
    fn from_code(n: i64) -> Mm4Error {
        usize::try_from(n)
            .ok()
            .and_then(|i| ERRORS.get(i))
            .map_or(Mm4Error::Other(n), |e| e.0)
    }

    fn from_name(s: &str) -> Mm4Error {
        ERRORS
            .iter()
            .find(|e| e.1 == s)
            .map_or(Mm4Error::Other(-1), |e| e.0)
    }

    /// What it means, in words.
    pub fn meaning(self) -> String {
        match ERRORS.iter().find(|e| e.0 == self) {
            Some(e) => e.2.to_owned(),
            None => format!("MM4 error {self:?}"),
        }
    }
}

/// The running method's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodState {
    Unknown,
    NoActiveMethod,
    Busy,
    Paused,
    ErrorPaused,
}

/// How the last method ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastResult {
    None,
    Success,
    Interrupted,
    Error,
}

/// MM4's application state (bit flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AppState(pub u32);

impl AppState {
    pub const WORKSPACE_LOADED: u32 = 0x1;
    pub const SIMULATION_MODE: u32 = 0x2;
    pub const METHOD_RUNNING: u32 = 0x4;
    pub const METHOD_PAUSED: u32 = 0x8;
    pub const METHOD_ERROR_PAUSED: u32 = 0x10;
    pub const APPLICATION_BLOCKED: u32 = 0x20;
    pub const ESTOP_ENGAGED: u32 = 0x40;
    pub const DEVICES_READY: u32 = 0x80;
    pub const INITIALIZATION_IN_PROGRESS: u32 = 0x100;

    pub fn has(self, flag: u32) -> bool {
        self.0 & flag != 0
    }

    /// The flags that are set, in words.
    pub fn describe(self) -> Vec<&'static str> {
        [
            (Self::WORKSPACE_LOADED, "workspace loaded"),
            (Self::SIMULATION_MODE, "Test mode (not executing)"),
            (Self::METHOD_RUNNING, "method running"),
            (Self::METHOD_PAUSED, "method paused"),
            (Self::METHOD_ERROR_PAUSED, "method paused on an error"),
            (Self::APPLICATION_BLOCKED, "waiting for someone at MM4"),
            (Self::ESTOP_ENGAGED, "E-STOP ENGAGED"),
            (Self::DEVICES_READY, "devices ready"),
            (Self::INITIALIZATION_IN_PROGRESS, "initializing"),
        ]
        .into_iter()
        .filter(|(f, _)| self.has(*f))
        .map(|(_, s)| s)
        .collect()
    }
}

/// The command object MM4 reads.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Request {
    pub command: u32,
    pub item_name: Option<String>,
    pub item_value: Option<String>,
    pub password: Option<String>,
}

/// MM4's reply.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub error: Mm4Error,
    pub app: AppState,
    pub item: String,
    pub method_state: MethodState,
    pub last_result: LastResult,
    pub result: String,
}

/// A notification MM4 sends to our listener.
#[derive(Debug, Clone, PartialEq)]
pub enum Notification {
    MethodComplete { method: String, failed: bool },
    VariableChanged { name: String, value: String },
    InitializationComplete { failed: bool, detail: String },
    ConnectionComplete { failed: bool, detail: String },
    Other(Json),
}

#[derive(Debug)]
pub enum ClientError {
    /// Couldn't reach MM4, or the connection broke.
    Io(String),
    /// MM4 answered with something that isn't the documented reply.
    BadReply(String),
    /// MM4 answered with an error code.
    Mm4 { error: Mm4Error, hint: String },
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Io(e) => write!(f, "couldn't talk to MM4: {e}"),
            ClientError::BadReply(e) => write!(f, "MM4's reply wasn't understood: {e}"),
            ClientError::Mm4 { error, hint } => {
                write!(f, "MM4 refused: {}", error.meaning())?;
                if !hint.is_empty() {
                    write!(f, " ({hint})")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ClientError {}

pub type ClientResult<T> = Result<T, ClientError>;

fn io(e: impl std::fmt::Display) -> ClientError {
    ClientError::Io(e.to_string())
}

/// A number, or its enum name (in case MM4 sends enums as names).
fn code(v: &Json, names: &[&str]) -> i64 {
    match v {
        Json::Number(n) => n.as_i64().unwrap_or(-1),
        Json::String(s) => names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(s))
            .and_then(|i| i64::try_from(i).ok())
            .unwrap_or(-1),
        _ => 0,
    }
}

fn text(v: Option<&Json>) -> String {
    match v {
        Some(Json::String(s)) => s.clone(),
        Some(Json::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

impl Reply {
    fn from_json(j: &Json) -> ClientResult<Reply> {
        let obj = j
            .as_object()
            .ok_or_else(|| ClientError::BadReply(format!("not an object: {j}")))?;
        let get = |k: &str| obj.get(k).unwrap_or(&Json::Null);
        let error = match get("Error") {
            Json::String(s) => Mm4Error::from_name(s),
            v => Mm4Error::from_code(code(v, &[])),
        };
        let app = match get("ApplicationState") {
            Json::Number(n) => AppState(u32::try_from(n.as_u64().unwrap_or(0)).unwrap_or(0)),
            _ => AppState(0),
        };
        let method_state = match code(
            get("MethodState"),
            &["Unknown", "NoActiveMethod", "Busy", "Paused", "ErrorPaused"],
        ) {
            1 => MethodState::NoActiveMethod,
            2 => MethodState::Busy,
            3 => MethodState::Paused,
            4 => MethodState::ErrorPaused,
            _ => MethodState::Unknown,
        };
        let last_result = match code(
            get("LastMethodResult"),
            &["None", "Success", "Interrupted", "Error"],
        ) {
            1 => LastResult::Success,
            2 => LastResult::Interrupted,
            3 => LastResult::Error,
            _ => LastResult::None,
        };
        Ok(Reply {
            error,
            app,
            item: text(obj.get("Item")),
            method_state,
            last_result,
            result: text(obj.get("Result")),
        })
    }
}

/// Read one complete JSON object from the stream (MM4 may or may not close
/// the connection after it).
fn read_json(stream: &mut TcpStream) -> ClientResult<Json> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if buf.is_empty() => return Err(io(e)),
            Err(_) => 0,
        };
        if n > 0 {
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > MAX_MESSAGE {
                return Err(ClientError::BadReply("reply too long".into()));
            }
        }
        let text = String::from_utf8_lossy(&buf);
        let t = text.trim();
        if !t.is_empty() {
            if let Ok(j) = serde_json::from_str::<Json>(t) {
                return Ok(j);
            }
        }
        if n == 0 {
            return Err(ClientError::BadReply(if t.is_empty() {
                "no reply".into()
            } else {
                format!("not JSON: {}", t.chars().take(200).collect::<String>())
            }));
        }
    }
}

/// A connection to one MM4.
#[derive(Debug, Clone)]
pub struct Client {
    pub server: SocketAddr,
    pub timeout: Duration,
    /// MM4's remote password, for commands that change things.
    pub password: Option<String>,
}

impl Client {
    pub fn new(host: &str, port: u16) -> ClientResult<Client> {
        let server = (host, port)
            .to_socket_addrs()
            .map_err(io)?
            .next()
            .ok_or_else(|| ClientError::Io(format!("no address for {host}")))?;
        Ok(Client {
            server,
            timeout: Duration::from_secs(5),
            password: None,
        })
    }

    /// One transaction: connect, send the command, read the reply.
    /// Returns MM4's reply whatever its error code.
    pub fn send(&self, req: &Request) -> ClientResult<Reply> {
        let mut s = TcpStream::connect_timeout(&self.server, self.timeout).map_err(io)?;
        s.set_read_timeout(Some(self.timeout)).map_err(io)?;
        s.set_write_timeout(Some(self.timeout)).map_err(io)?;
        let body = serde_json::to_string(req).map_err(io)?;
        s.write_all(body.as_bytes()).map_err(io)?;
        s.flush().map_err(io)?;
        let j = read_json(&mut s)?;
        Reply::from_json(&j)
    }

    /// Send, and treat any MM4 error code as an error.
    fn call(
        &self,
        cmd: Command,
        name: Option<&str>,
        value: Option<&str>,
        with_password: bool,
    ) -> ClientResult<Reply> {
        let req = Request {
            command: cmd as u32,
            item_name: name.map(str::to_owned),
            item_value: value.map(str::to_owned),
            password: if with_password {
                Some(self.password.clone().unwrap_or_default())
            } else {
                None
            },
        };
        let r = self.send(&req)?;
        if r.error != Mm4Error::Ok {
            return Err(ClientError::Mm4 {
                error: r.error,
                hint: r.result.clone(),
            });
        }
        Ok(r)
    }

    /// Application state, workspace name (`item`), worktables (`result`).
    pub fn application_state(&self) -> ClientResult<Reply> {
        self.call(Command::GetApplicationState, None, None, false)
    }

    /// The running method(s) (`result`) and their state.
    pub fn method_state(&self) -> ClientResult<Reply> {
        self.call(Command::GetMethodState, None, None, false)
    }

    pub fn last_method_result(&self) -> ClientResult<Reply> {
        self.call(Command::GetLastMethodResult, None, None, false)
    }

    pub fn get_variable(&self, name: &str) -> ClientResult<String> {
        self.call(Command::GetVariable, Some(name), None, false)
            .map(|r| r.result)
    }

    pub fn get_input(&self, name: &str) -> ClientResult<String> {
        self.call(Command::GetInput, Some(name), None, false)
            .map(|r| r.result)
    }

    pub fn query_location(&self, worktable: &str, location: &str) -> ClientResult<String> {
        self.call(
            Command::QueryWorktableLocation,
            Some(worktable),
            Some(location),
            false,
        )
        .map(|r| r.result)
    }

    pub fn query_plate(&self, worktable: &str, plate: &str) -> ClientResult<String> {
        self.call(
            Command::QueryWorktablePlate,
            Some(worktable),
            Some(plate),
            false,
        )
        .map(|r| r.result)
    }

    pub fn query_barcode(&self, worktable: &str, barcode: &str) -> ClientResult<String> {
        self.call(
            Command::QueryWorktableBarcode,
            Some(worktable),
            Some(barcode),
            false,
        )
        .map(|r| r.result)
    }

    /// Start a method (it moves the instrument).
    pub fn start_method(&self, method: &str) -> ClientResult<Reply> {
        self.call(Command::StartMethod, Some(method), None, true)
    }

    /// Stop every running method.
    pub fn stop_method(&self) -> ClientResult<Reply> {
        self.call(Command::StopMethod, None, None, true)
    }

    pub fn set_variable(&self, name: &str, value: &str) -> ClientResult<Reply> {
        self.call(Command::SetVariable, Some(name), Some(value), true)
    }

    /// Initialize the hardware; `notify_port` is our listener's port.
    pub fn initialize_hardware(&self, notify_port: u16) -> ClientResult<Reply> {
        self.call(
            Command::InitializeHardware,
            None,
            Some(&notify_port.to_string()),
            true,
        )
    }

    pub fn connect_hardware(&self, notify_port: u16) -> ClientResult<Reply> {
        self.call(
            Command::ConnectHardware,
            None,
            Some(&notify_port.to_string()),
            true,
        )
    }

    pub fn clear_errors(&self) -> ClientResult<Reply> {
        self.call(Command::ClearErrors, None, None, true)
    }

    /// Ask for (or stop) method notifications to our listener's port.
    pub fn watch_methods(&self, notify_port: u16, on: bool) -> ClientResult<Reply> {
        let v = format!("{}{notify_port}", if on { "WATCH" } else { "DONT_WATCH" });
        self.call(Command::MethodWatch, None, Some(&v), false)
    }

    pub fn watch_variable(&self, name: &str, notify_port: u16, on: bool) -> ClientResult<Reply> {
        let v = format!("{}{notify_port}", if on { "WATCH" } else { "DONT_WATCH" });
        self.call(Command::VariableWatch, Some(name), Some(&v), false)
    }
}

impl Notification {
    pub fn from_json(j: &Json) -> Notification {
        let get = |k: &str| text(j.get(k));
        let kind = code(
            j.get("NotificationType").unwrap_or(&Json::Null),
            &[
                "Unknown",
                "MethodComplete",
                "VariableChanged",
                "InitializationComplete",
                "ConnectionComplete",
            ],
        );
        let failed = |s: &str| s.eq_ignore_ascii_case("ERROR");
        match kind {
            1 => Notification::MethodComplete {
                failed: failed(&get("ItemValue")),
                method: get("ItemName"),
            },
            2 => Notification::VariableChanged {
                name: get("ItemName"),
                value: get("ItemValue"),
            },
            3 => Notification::InitializationComplete {
                failed: failed(&get("ItemName")),
                detail: get("ItemValue"),
            },
            4 => Notification::ConnectionComplete {
                failed: failed(&get("ItemName")),
                detail: get("ItemValue"),
            },
            _ => Notification::Other(j.clone()),
        }
    }
}

/// Listen for MM4's notifications on `port` (0: any free port). Returns the
/// port and a channel of notifications; the listener runs until the
/// receiver is dropped.
pub fn listen(port: u16) -> ClientResult<(u16, Receiver<Notification>)> {
    let listener = TcpListener::bind(("0.0.0.0", port)).map_err(io)?;
    let port = listener.local_addr().map_err(io)?.port();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            if let Ok(j) = read_json(&mut s) {
                if tx.send(Notification::from_json(&j)).is_err() {
                    break;
                }
            }
        }
    });
    Ok((port, rx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A stand-in MM4: answers each connection from `answer`, recording
    /// what it was sent.
    fn fake_mm4(answer: impl Fn(&Json) -> Json + Send + 'static) -> (u16, Arc<Mutex<Vec<Json>>>) {
        let l = TcpListener::bind("127.0.0.1:0").ok();
        let Some(l) = l else {
            return (0, Arc::default());
        };
        let port = l.local_addr().map(|a| a.port()).unwrap_or(0);
        let seen: Arc<Mutex<Vec<Json>>> = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                let Ok(j) = read_json(&mut c) else { continue };
                if let Ok(mut v) = log.lock() {
                    v.push(j.clone());
                }
                let _ = c.write_all(answer(&j).to_string().as_bytes());
            }
        });
        (port, seen)
    }

    fn client(port: u16) -> ClientResult<Client> {
        let mut c = Client::new("127.0.0.1", port)?;
        c.password = Some("pw".into());
        Ok(c)
    }

    #[test]
    fn reads_state_and_starts_a_method_with_the_password() -> ClientResult<()> {
        let (port, seen) = fake_mm4(|req| {
            let cmd = req["Command"].as_i64().unwrap_or(0);
            match cmd {
                5 => {
                    serde_json::json!({"Command":5,"Error":0,"ApplicationState":0x81,"Item":"LO491 gj 96SV","Result":"Lynx.Left","MethodState":1,"LastMethodResult":0})
                }
                1 if req["Password"] == "pw" => {
                    serde_json::json!({"Command":1,"Error":0,"ApplicationState":0x85})
                }
                1 => serde_json::json!({"Command":1,"Error":16,"Result":"bad password"}),
                3 => {
                    serde_json::json!({"Command":3,"Error":0,"MethodState":"Busy","Result":"IMCStips_1mL;Aspirate(96SV) 12"})
                }
                _ => serde_json::json!({"Error":18}),
            }
        });
        let c = client(port)?;
        let s = c.application_state()?;
        assert_eq!(s.item, "LO491 gj 96SV");
        assert!(s.app.has(AppState::WORKSPACE_LOADED) && s.app.has(AppState::DEVICES_READY));
        assert_eq!(s.app.describe(), vec!["workspace loaded", "devices ready"]);
        c.start_method("IMCStips_1mL gj fixed")?;
        let m = c.method_state()?;
        assert_eq!(m.method_state, MethodState::Busy);
        let mut wrong = client(port)?;
        wrong.password = Some("nope".into());
        match wrong.start_method("x") {
            Err(ClientError::Mm4 { error, hint }) => {
                assert_eq!(error, Mm4Error::RemoteControlPswdNotValid);
                assert_eq!(hint, "bad password");
            }
            other => return Err(ClientError::BadReply(format!("{other:?}"))),
        }
        let sent = seen.lock().map(|v| v.clone()).unwrap_or_default();
        let start = sent
            .iter()
            .find(|j| j["Command"] == 1)
            .cloned()
            .unwrap_or_default();
        assert_eq!(start["ItemName"], "IMCStips_1mL gj fixed");
        assert_eq!(start["Password"], "pw");
        // Reads don't send the password.
        let state = sent
            .iter()
            .find(|j| j["Command"] == 5)
            .cloned()
            .unwrap_or_default();
        assert!(state["Password"].is_null());
        Ok(())
    }

    #[test]
    fn watch_sends_the_port_and_notifications_arrive() -> ClientResult<()> {
        let (port, seen) = fake_mm4(|_| serde_json::json!({"Error":0}));
        let (listen_port, rx) = listen(0)?;
        client(port)?.watch_methods(listen_port, true)?;
        let sent = seen.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(sent[0]["ItemValue"], format!("WATCH{listen_port}"));
        // MM4 connects back with a notification.
        let mut s = TcpStream::connect(("127.0.0.1", listen_port)).map_err(io)?;
        s.write_all(br#"{"NotificationType":1,"ItemName":"IMCStips_1mL","ItemValue":"ERROR","ApplicationState":1}"#)
            .map_err(io)?;
        drop(s);
        let n = rx.recv_timeout(Duration::from_secs(5)).map_err(io)?;
        assert_eq!(
            n,
            Notification::MethodComplete {
                method: "IMCStips_1mL".into(),
                failed: true
            }
        );
        Ok(())
    }

    #[test]
    fn unreachable_mm4_is_a_clear_error() -> ClientResult<()> {
        // Port 1 on localhost: nothing listens there.
        let mut c = Client::new("127.0.0.1", 1)?;
        c.timeout = Duration::from_millis(500);
        assert!(matches!(c.application_state(), Err(ClientError::Io(_))));
        Ok(())
    }
}
