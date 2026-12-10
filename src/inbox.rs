//! Messages from other threads to the main loop: actions from the IPC,
//! changes of the chrome's settings and theme, X's windows.
//! Each send also writes a byte to a
//! socket the main loop polls, so it wakes up.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};

/// One message for the main loop.
#[derive(Debug, Clone)]
pub enum Inbound {
    /// Run an action (from the IPC).
    Action(victi_config::Action),
    /// An IPC request that names an output (by its connector name).
    OnOutput(OutputRequest),
    /// For what metator draws: its settings and theme changed, or one of
    /// its actions (switcher, overview) from the IPC.
    Chrome(crate::chrome::ChromeMessage),
    /// limen.toml changed: its `[motion]` says how a switch of workspace is
    /// drawn.
    Motion(Box<victi_config::ConfigEvent<victi_config::LimenConfig>>),
    /// A file in the scripts' folder changed.
    ScriptsChanged,
    /// A script's timer is due.
    ScriptTimer,
    /// `action overview ...` from the IPC, with where its one-line reply
    /// goes (it says whether the overview opened, and for how many windows).
    Overview(OverviewRequest, std::sync::mpsc::Sender<serde_json::Value>),
    /// X's windows changed (`crate::x11`): an update takes what they say.
    X11,
    /// A `script ...` request from the IPC (or an action only a script
    /// knows), with where its one-line reply goes.
    Script(ScriptRequest, std::sync::mpsc::Sender<serde_json::Value>),
    /// `corner trigger OUTPUT CORNER` from the IPC: that hot corner runs
    /// in the next update, if nothing keeps it; the reply says whether.
    Corner(String, victi_config::Corner, std::sync::mpsc::Sender<serde_json::Value>),
    /// `set-struts`, held by `owner`.
    Struts {
        owner: crate::clients::Owner,
        name: String,
        output: Option<String>,
        sides: [u32; 4],
    },
    /// `clear-struts NAME`.
    ClearStruts(String),
    /// `plugin-keys ...`: the enabled plugins' shortcuts, (chord, plugin,
    /// action) each, registered in the next update.
    PluginKeys(Vec<(victi_config::Chord, String, String)>),
    /// `plugin-remaps ...`: the enabled plugins' key remap tables
    /// (`crate::remaps`), given to limen from the next update on.
    PluginRemaps(Vec<victi_config::plugin::remap::Table>),
    /// `plugin-mode ...` or `plugin-mode-end ...`: a plugin's keyboard
    /// mode (`chrome::keymode`), answered in the next update.
    PluginMode(
        crate::chrome::keymode::Request,
        std::sync::mpsc::Sender<serde_json::Value>,
    ),
    /// What held struts went (a process ended, a connection closed): they
    /// go.
    OwnerGone(crate::clients::Owner),
    /// `set-palette`: the frames' colours over victi.toml's.
    Palette {
        reset: bool,
        colors: Vec<(String, Option<victi_config::Color>)>,
    },
    /// `window-effect` (checked): for the window of that identifier, or the
    /// focused one.
    WindowEffect {
        window: Option<String>,
        key: String,
        value: String,
    },
}

/// What the IPC asks of the scripts (`metator msg script ...`).
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptRequest {
    List,
    Reload,
    Disable(String),
    Enable(String),
    Eval(String),
    /// `action set-layout NAME` for a scripted layout.
    SetLayout(String),
    /// `action NAME ARGS...` for a name no built-in action has.
    Action {
        name: String,
        args: Vec<String>,
    },
}

/// `action overview [--app ID]... [--output NAME] [--name TEXT]`: the
/// overview of an output (the focused one if none is named), for these
/// programs' windows from all its workspaces (none: as `toggle-overview`
/// opens it), naming them `name` (else their app ids).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverviewRequest {
    pub apps: Vec<String>,
    pub output: Option<String>,
    pub name: Option<String>,
}

/// What the IPC asks of a named output, or of a window named by its
/// identifier (`windows[].id` in the state).
#[derive(Debug, Clone, PartialEq)]
pub enum OutputRequest {
    /// `focus-workspace N OUTPUT`: show workspace N (from 1) there and focus it.
    FocusWorkspace { workspace: usize, output: String },
    /// `focus-output NAME`.
    Focus(String),
    /// `focus-window ID`: show its workspace, bring it back if it is
    /// minimized, focus it (what the switcher and the overview do).
    FocusWindow(String),
    /// `close-window ID`: ask that window to close.
    CloseWindow(String),
    /// `minimize-window ID`: hide it until it is focused again, as its own
    /// request to be minimized would.
    MinimizeWindow(String),
    /// `move-window-to-workspace WORKSPACE --window ID [--follow]`: that
    /// window to that workspace, the view following it or not.
    MoveWindow {
        window: String,
        workspace: crate::ipc::WorkspaceTarget,
        follow: bool,
    },
}

/// Which keyboard layout `switch-layout` asks for (N from 0, as the
/// state's `keyboard.layout` counts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutChoice {
    Next,
    Index(u32),
}

/// The receiving end, owned by the main loop.
pub struct Inbox {
    rx: Receiver<Inbound>,
    tx: Sender<Inbound>,
    wake: UnixStream,
    waker: UnixStream,
}

/// A sending end, for any thread.
pub struct InboxSender {
    tx: Sender<Inbound>,
    waker: UnixStream,
}

impl Inbox {
    pub fn new() -> io::Result<Inbox> {
        let (wake, waker) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        waker.set_nonblocking(true)?;
        let (tx, rx) = mpsc::channel();
        Ok(Inbox { rx, tx, wake, waker })
    }

    pub fn sender(&self) -> io::Result<InboxSender> {
        Ok(InboxSender {
            tx: self.tx.clone(),
            waker: self.waker.try_clone()?,
        })
    }

    /// The socket that becomes readable when something was sent.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Everything sent so far.
    pub fn drain(&self) -> Vec<Inbound> {
        let mut buf = [0u8; 64];
        loop {
            match (&self.wake).read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        self.rx.try_iter().collect()
    }
}

impl InboxSender {
    /// Another sending end, for another thread.
    pub fn try_clone(&self) -> Option<InboxSender> {
        Some(InboxSender {
            tx: self.tx.clone(),
            waker: self.waker.try_clone().ok()?,
        })
    }

    /// Sends a message; false if the main loop is gone.
    pub fn send(&self, message: Inbound) -> bool {
        if self.tx.send(message).is_err() {
            return false;
        }
        // A full socket means a wake-up is pending already.
        match (&self.waker).write_all(&[1]) {
            Ok(()) => true,
            Err(e) => e.kind() == io::ErrorKind::WouldBlock,
        }
    }
}
