//! One SSH connection to a server, and everything Fenestra does over it:
//! running commands, reading and writing files over SFTP, and interactive
//! shells for the terminal.
//!
//! Every method is `async` and must run on the [`crate::Engine`]'s runtime.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client;
use russh::keys::{decode_secret_key, HashAlg, PrivateKeyWithHashAlg};
use russh::ChannelMsg;
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, OnceCell};

use crate::quote::sh_quote;

/// How to prove who you are to the server. Secrets live only in memory for
/// the length of one connect call: Fenestra never writes them to disk.
#[derive(Clone)]
pub enum Auth {
    /// A private key file, like `~/.ssh/id_ed25519`.
    KeyFile {
        path: PathBuf,
        passphrase: Option<String>,
    },
    /// A private key's text, pasted in.
    KeyText {
        text: String,
        passphrase: Option<String>,
    },
    Password(String),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Auth::KeyFile { path, .. } => write!(f, "KeyFile({})", path.display()),
            Auth::KeyText { .. } => write!(f, "KeyText(..)"),
            Auth::Password(_) => write!(f, "Password(..)"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConnectOptions {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
    /// The SHA256 fingerprint we saw last time, if any.
    pub known_fingerprint: Option<String>,
    /// Accept a server we haven't seen before. Only set this after the person
    /// has seen the fingerprint and said yes.
    pub accept_new_host: bool,
    pub timeout: Duration,
}

impl ConnectOptions {
    pub fn new(host: impl Into<String>, port: u16, user: impl Into<String>, auth: Auth) -> Self {
        Self {
            host: host.into(),
            port,
            user: user.into(),
            auth,
            known_fingerprint: None,
            accept_new_host: false,
            timeout: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("This is the first time you're connecting to this server. Its key fingerprint is {fingerprint}.")]
    UnknownHost { fingerprint: String },
    #[error("The server's key has changed since last time (was {expected}, now {got}). This can mean someone is pretending to be your server, so Fenestra stopped.")]
    HostKeyChanged { expected: String, got: String },
    #[error("The server didn't accept that user name and key or password.")]
    AuthFailed,
    #[error("Couldn't read the private key: {0}")]
    Key(String),
    #[error("Couldn't reach {0}: {1}")]
    Network(String, String),
    #[error("The server took too long to answer.")]
    Timeout,
    #[error("{0}")]
    Other(String),
}

#[derive(Default)]
struct HostCheck {
    seen: Option<String>,
    rejected: bool,
}

struct Handler {
    expected: Option<String>,
    accept_new: bool,
    check: Arc<Mutex<HostCheck>>,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fp = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let ok = match &self.expected {
            Some(expected) => *expected == fp,
            None => self.accept_new,
        };
        let mut check = self.check.lock().unwrap();
        check.seen = Some(fp);
        check.rejected = !ok;
        Ok(ok)
    }
}

/// What a finished command printed.
#[derive(Clone, Debug, Default)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub status: Option<u32>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }

    /// Stdout when the command worked, otherwise an error with stderr.
    pub fn into_result(self) -> anyhow::Result<String> {
        if self.ok() {
            Ok(self.stdout)
        } else {
            let msg = self.stderr.trim();
            let msg = if msg.is_empty() {
                self.stdout.trim()
            } else {
                msg
            };
            anyhow::bail!(
                "{}",
                if msg.is_empty() {
                    format!("the command stopped with code {:?}", self.status)
                } else {
                    msg.to_string()
                }
            )
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    Dir,
    File,
    Link,
    Other,
}

/// A file or folder on the server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub kind: EntryKind,
    /// For links: true when the link points at a folder.
    pub link_to_dir: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub owner: String,
    pub group: String,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir || (self.kind == EntryKind::Link && self.link_to_dir)
    }

    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }

    /// `rwxr-xr-x`.
    pub fn permissions(&self) -> String {
        crate::paths::rwx(self.mode)
    }
}

/// An open connection. Cheap to clone: clones share one connection.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Inner>,
}

struct Inner {
    handle: client::Handle<Handler>,
    sftp: OnceCell<SftpSession>,
    pub host: String,
    pub port: u16,
    pub user: String,
    fingerprint: String,
    /// The sudo password, kept in memory for this connection only, after the
    /// person typed it into the elevation prompt. Never written anywhere.
    sudo: Mutex<Option<String>>,
}

/// An admin command needs the sudo password and none is set yet. Ask the
/// person for it, pass it to [`Session::set_sudo_password`], then try again.
#[derive(Debug, thiserror::Error)]
#[error("this needs the administrator (sudo) password")]
pub struct SudoPasswordNeeded;

/// The sudo password someone typed was wrong.
#[derive(Debug, thiserror::Error)]
#[error("that password didn't work")]
pub struct SudoPasswordWrong;

fn needs_password(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    s.contains("a password is required")
        || s.contains("interactive authentication is required")
        || s.contains("authentication failed")
        || s.contains("authentication required")
        || s.contains("a terminal is required")
        || s.contains("no password was provided")
        || s.contains("incorrect password")
        || s.contains("sorry, try again")
}

#[cfg(test)]
mod sudo_tests {
    use super::needs_password;

    #[test]
    fn knows_when_sudo_wants_a_password() {
        // Classic sudo and newer versions word it differently.
        assert!(needs_password("sudo: a password is required\n"));
        assert!(needs_password(
            "sudo: interactive authentication is required\n"
        ));
        assert!(needs_password(
            "sudo: a terminal is required to read the password"
        ));
        // sudo-rs, the default on newer Ubuntu, after a wrong password.
        assert!(needs_password(
            "sudo: Authentication failed, try again.\nsudo: Authentication required but not attempted"
        ));
        assert!(!needs_password("sudo: unknown user: nobody2"));
    }
}

impl Session {
    /// Connects and signs in. On success the server's fingerprint is in
    /// [`Session::fingerprint`]; save it so the next connect can check it.
    pub async fn connect(opts: ConnectOptions) -> Result<Session, ConnectError> {
        let key = match &opts.auth {
            Auth::KeyFile { path, passphrase } => {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| ConnectError::Key(format!("{}: {e}", path.display())))?;
                Some(decode_secret_key(&text, passphrase.as_deref()).map_err(key_error)?)
            }
            Auth::KeyText { text, passphrase } => {
                Some(decode_secret_key(text, passphrase.as_deref()).map_err(key_error)?)
            }
            Auth::Password(_) => None,
        };

        let mut config = client::Config::default();
        config.inactivity_timeout = None;
        config.keepalive_interval = Some(Duration::from_secs(20));
        config.keepalive_max = 3;
        let config = Arc::new(config);
        let check = Arc::new(Mutex::new(HostCheck::default()));
        let handler = Handler {
            expected: opts.known_fingerprint.clone(),
            accept_new: opts.accept_new_host,
            check: check.clone(),
        };
        let addr = (opts.host.as_str(), opts.port);
        let connecting = client::connect(config, addr, handler);
        let result = tokio::time::timeout(opts.timeout, connecting).await;
        let host_check = |check: &Arc<Mutex<HostCheck>>| {
            let c = check.lock().unwrap();
            if c.rejected {
                let got = c.seen.clone().unwrap_or_default();
                return Some(match &opts.known_fingerprint {
                    Some(expected) => ConnectError::HostKeyChanged {
                        expected: expected.clone(),
                        got,
                    },
                    None => ConnectError::UnknownHost { fingerprint: got },
                });
            }
            None
        };
        let mut handle = match result {
            Err(_) => return Err(ConnectError::Timeout),
            Ok(Err(e)) => {
                if let Some(err) = host_check(&check) {
                    return Err(err);
                }
                return Err(ConnectError::Network(
                    format!("{}:{}", opts.host, opts.port),
                    e.to_string(),
                ));
            }
            Ok(Ok(h)) => h,
        };
        if let Some(err) = host_check(&check) {
            return Err(err);
        }
        let fingerprint = check.lock().unwrap().seen.clone().unwrap_or_default();

        let signed_in = match (&opts.auth, key) {
            (Auth::Password(pw), _) => handle
                .authenticate_password(opts.user.clone(), pw.clone())
                .await
                .map_err(|e| ConnectError::Other(e.to_string()))?
                .success(),
            (_, Some(key)) => {
                let hash = handle
                    .best_supported_rsa_hash()
                    .await
                    .map_err(|e| ConnectError::Other(e.to_string()))?
                    .flatten();
                handle
                    .authenticate_publickey(
                        opts.user.clone(),
                        PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                    )
                    .await
                    .map_err(|e| ConnectError::Other(e.to_string()))?
                    .success()
            }
            _ => false,
        };
        if !signed_in {
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
            return Err(ConnectError::AuthFailed);
        }

        Ok(Session {
            inner: Arc::new(Inner {
                handle,
                sftp: OnceCell::new(),
                host: opts.host,
                port: opts.port,
                user: opts.user,
                fingerprint,
                sudo: Mutex::new(None),
            }),
        })
    }

    pub fn host(&self) -> &str {
        &self.inner.host
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn user(&self) -> &str {
        &self.inner.user
    }

    /// `SHA256:...` of the server's host key.
    pub fn fingerprint(&self) -> &str {
        &self.inner.fingerprint
    }

    pub fn is_closed(&self) -> bool {
        self.inner.handle.is_closed()
    }

    pub async fn disconnect(&self) {
        if let Some(sftp) = self.inner.sftp.get() {
            let _ = sftp.close().await;
        }
        let _ = self
            .inner
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
    }

    /// Runs one command and waits for it to finish.
    pub async fn exec(&self, command: &str) -> anyhow::Result<Output> {
        let mut channel = self.inner.handle.channel_open_session().await?;
        channel.exec(true, command).await?;
        let mut out = Output::default();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => stdout.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, ext: 1 } => stderr.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => out.status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        out.stdout = String::from_utf8_lossy(&stdout).into_owned();
        out.stderr = String::from_utf8_lossy(&stderr).into_owned();
        Ok(out)
    }

    /// Runs a command that needs root: plain when we are root, else through
    /// `sudo -n`, which fails at once instead of waiting for a password.
    /// Runs `command` and feeds `input` to its standard input.
    pub async fn exec_input(&self, command: &str, input: &[u8]) -> anyhow::Result<Output> {
        let mut channel = self.inner.handle.channel_open_session().await?;
        channel.exec(true, command).await?;
        channel.data(input).await?;
        channel.eof().await?;
        let mut out = Output::default();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => stdout.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, ext: 1 } => stderr.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => out.status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        out.stdout = String::from_utf8_lossy(&stdout).into_owned();
        out.stderr = String::from_utf8_lossy(&stderr).into_owned();
        Ok(out)
    }

    /// Runs `command` as root: directly when signed in as root, otherwise
    /// through sudo. When sudo wants a password that hasn't been given yet,
    /// this fails with [`SudoPasswordNeeded`].
    pub async fn exec_admin(&self, command: &str, is_root: bool) -> anyhow::Result<Output> {
        if is_root {
            return self.exec(command).await;
        }
        let password = self.inner.sudo.lock().unwrap().clone();
        let out = match &password {
            Some(pw) => {
                let mut input = pw.clone().into_bytes();
                input.push(b'\n');
                self.exec_input(
                    &format!("sudo -S -p '' sh -c {}", sh_quote(command)),
                    &input,
                )
                .await?
            }
            None => {
                self.exec(&format!("sudo -n sh -c {}", sh_quote(command)))
                    .await?
            }
        };
        if !out.ok() && needs_password(&out.stderr) {
            if password.is_some() {
                // The saved password stopped working (it was changed).
                *self.inner.sudo.lock().unwrap() = None;
            }
            return Err(SudoPasswordNeeded.into());
        }
        Ok(out)
    }

    /// Checks a sudo password and, when it works, keeps it in memory for this
    /// connection so admin commands stop asking.
    pub async fn set_sudo_password(&self, password: &str) -> anyhow::Result<()> {
        let mut input = password.as_bytes().to_vec();
        input.push(b'\n');
        let out = self.exec_input("sudo -k; sudo -S -p '' -v", &input).await?;
        if out.ok() {
            *self.inner.sudo.lock().unwrap() = Some(password.to_string());
            Ok(())
        } else if needs_password(&out.stderr) {
            Err(SudoPasswordWrong.into())
        } else {
            out.into_result()?;
            Ok(())
        }
    }

    /// Whether a sudo password is held for this connection.
    pub fn has_sudo_password(&self) -> bool {
        self.inner.sudo.lock().unwrap().is_some()
    }

    /// Starts a long-running command without a terminal and streams its
    /// output: for programs that talk in lines, like Claude Code.
    pub async fn spawn(&self, command: &str) -> anyhow::Result<Spawned> {
        let channel = self.inner.handle.channel_open_session().await?;
        channel.exec(true, command).await?;
        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<ShellInput>();
        let (out_tx, out_rx) = mpsc::unbounded_channel::<ProcessEvent>();
        tokio::spawn(async move {
            let (mut read, write) = channel.split();
            loop {
                tokio::select! {
                    msg = read.wait() => match msg {
                        Some(ChannelMsg::Data { data }) => {
                            if out_tx.send(ProcessEvent::Stdout(data.to_vec())).is_err() { break; }
                        }
                        Some(ChannelMsg::ExtendedData { data, .. }) => {
                            if out_tx.send(ProcessEvent::Stderr(data.to_vec())).is_err() { break; }
                        }
                        Some(ChannelMsg::ExitStatus { exit_status }) => {
                            let _ = out_tx.send(ProcessEvent::Exited(Some(exit_status)));
                        }
                        Some(ChannelMsg::Close) | None => {
                            let _ = out_tx.send(ProcessEvent::Closed);
                            break;
                        }
                        _ => {}
                    },
                    input = in_rx.recv() => match input {
                        Some(ShellInput::Data(bytes)) => {
                            if write.data_bytes(bytes).await.is_err() { break; }
                        }
                        Some(ShellInput::Resize { .. }) => {}
                        Some(ShellInput::Close) | None => {
                            let _ = write.eof().await;
                            let _ = write.close().await;
                            break;
                        }
                    }
                }
            }
        });
        Ok(Spawned {
            input: in_tx,
            output: Some(out_rx),
        })
    }

    /// Makes a port on the server reachable on this computer, like
    /// `ssh -L`: connections to the returned local port (on 127.0.0.1 only)
    /// go through this SSH connection to `host:port` as the server sees it.
    /// Tries the same port number first, so a browser's saved sign-ins for
    /// it keep working between runs. Stops when the [`Forward`] is dropped.
    pub async fn forward(&self, host: &str, port: u16) -> anyhow::Result<Forward> {
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => l,
            Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?,
        };
        let local = listener.local_addr()?.port();
        let session = self.clone();
        let host = host.to_string();
        let task = tokio::spawn(async move {
            while let Ok((mut socket, peer)) = listener.accept().await {
                let session = session.clone();
                let host = host.clone();
                tokio::spawn(async move {
                    let Ok(channel) = session
                        .inner
                        .handle
                        .channel_open_direct_tcpip(
                            host,
                            port as u32,
                            "127.0.0.1",
                            peer.port() as u32,
                        )
                        .await
                    else {
                        return;
                    };
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                });
            }
        });
        Ok(Forward {
            port: local,
            task: task.abort_handle(),
        })
    }

    async fn sftp(&self) -> anyhow::Result<&SftpSession> {
        self.inner
            .sftp
            .get_or_try_init(|| async {
                let channel = self.inner.handle.channel_open_session().await?;
                channel.request_subsystem(true, "sftp").await?;
                let sftp = SftpSession::new(channel.into_stream()).await?;
                sftp.set_timeout(30);
                anyhow::Ok(sftp)
            })
            .await
    }

    /// The signed-in user's home folder.
    pub async fn home(&self) -> anyhow::Result<String> {
        Ok(self.sftp().await?.canonicalize(".").await?)
    }

    pub async fn canonicalize(&self, path: &str) -> anyhow::Result<String> {
        Ok(self.sftp().await?.canonicalize(path).await?)
    }

    /// Lists a folder, folders first, then by name.
    pub async fn list_dir(&self, path: &str) -> anyhow::Result<Vec<Entry>> {
        let sftp = self.sftp().await?;
        let mut out = Vec::new();
        let mut links = Vec::new();
        for item in sftp.read_dir(path).await? {
            let name = item.file_name();
            let full = crate::paths::join(path, &name);
            let meta = item.metadata();
            let kind = if meta.is_symlink() {
                links.push(out.len());
                EntryKind::Link
            } else if meta.is_dir() {
                EntryKind::Dir
            } else if meta.is_regular() {
                EntryKind::File
            } else {
                EntryKind::Other
            };
            out.push(Entry {
                name,
                path: full,
                kind,
                link_to_dir: false,
                size: meta.size.unwrap_or(0),
                modified: meta.mtime.unwrap_or(0) as u64,
                mode: meta.permissions.unwrap_or(0),
                uid: meta.uid.unwrap_or(0),
                gid: meta.gid.unwrap_or(0),
                owner: meta.user.clone().unwrap_or_default(),
                group: meta.group.clone().unwrap_or_default(),
            });
        }
        for i in links {
            if let Ok(target) = sftp.metadata(out[i].path.clone()).await {
                out[i].link_to_dir = target.is_dir();
            }
        }
        crate::paths::sort_entries(&mut out);
        Ok(out)
    }

    pub async fn stat(&self, path: &str) -> anyhow::Result<Entry> {
        let sftp = self.sftp().await?;
        let meta = sftp.symlink_metadata(path).await?;
        let kind = if meta.is_symlink() {
            EntryKind::Link
        } else if meta.is_dir() {
            EntryKind::Dir
        } else if meta.is_regular() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        let link_to_dir = kind == EntryKind::Link
            && sftp
                .metadata(path)
                .await
                .map(|m| m.is_dir())
                .unwrap_or(false);
        Ok(Entry {
            name: crate::paths::file_name(path).to_string(),
            path: path.to_string(),
            kind,
            link_to_dir,
            size: meta.size.unwrap_or(0),
            modified: meta.mtime.unwrap_or(0) as u64,
            mode: meta.permissions.unwrap_or(0),
            uid: meta.uid.unwrap_or(0),
            gid: meta.gid.unwrap_or(0),
            owner: meta.user.clone().unwrap_or_default(),
            group: meta.group.clone().unwrap_or_default(),
        })
    }

    /// Reads a whole file, refusing ones bigger than `max` bytes.
    pub async fn read_file(&self, path: &str, max: u64) -> anyhow::Result<Vec<u8>> {
        let sftp = self.sftp().await?;
        let meta = sftp.metadata(path).await?;
        let size = meta.size.unwrap_or(0);
        if size > max {
            anyhow::bail!(
                "{} is {}, which is too big to open here (the limit is {}).",
                crate::paths::file_name(path),
                crate::parse::human_bytes(size),
                crate::parse::human_bytes(max)
            );
        }
        let mut file = sftp.open(path).await?;
        let mut buf = Vec::with_capacity(size as usize);
        file.read_to_end(&mut buf).await?;
        Ok(buf)
    }

    pub async fn write_file(&self, path: &str, data: &[u8]) -> anyhow::Result<()> {
        let sftp = self.sftp().await?;
        let mut file = sftp.create(path).await?;
        file.write_all(data).await?;
        file.shutdown().await?;
        Ok(())
    }

    pub async fn mkdir(&self, path: &str) -> anyhow::Result<()> {
        Ok(self.sftp().await?.create_dir(path).await?)
    }

    pub async fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        Ok(self.sftp().await?.rename(from, to).await?)
    }

    pub async fn exists(&self, path: &str) -> anyhow::Result<bool> {
        Ok(self.sftp().await?.try_exists(path).await?)
    }

    /// Deletes files and whole folders.
    pub async fn remove(&self, paths: &[String]) -> anyhow::Result<()> {
        for p in paths {
            crate::paths::check_safe_to_delete(p)?;
        }
        let args: Vec<String> = paths.iter().map(|p| sh_quote(p)).collect();
        self.exec(&format!("rm -rf -- {}", args.join(" ")))
            .await?
            .into_result()?;
        Ok(())
    }

    /// Copies files or folders into `dest_dir`, keeping their names.
    pub async fn copy_into(&self, paths: &[String], dest_dir: &str) -> anyhow::Result<()> {
        let args: Vec<String> = paths.iter().map(|p| sh_quote(p)).collect();
        self.exec(&format!(
            "cp -a -- {} {}",
            args.join(" "),
            sh_quote(dest_dir)
        ))
        .await?
        .into_result()?;
        Ok(())
    }

    /// Moves files or folders into `dest_dir`, keeping their names.
    pub async fn move_into(&self, paths: &[String], dest_dir: &str) -> anyhow::Result<()> {
        let args: Vec<String> = paths.iter().map(|p| sh_quote(p)).collect();
        self.exec(&format!("mv -- {} {}", args.join(" "), sh_quote(dest_dir)))
            .await?
            .into_result()?;
        Ok(())
    }

    /// Sends a file from this computer to the server.
    pub async fn upload(
        &self,
        local: &Path,
        remote: &str,
        progress: impl Fn(u64, u64) + Send,
    ) -> anyhow::Result<()> {
        let sftp = self.sftp().await?;
        let mut src = tokio::fs::File::open(local).await?;
        let total = src.metadata().await?.len();
        let mut dst = sftp.create(remote).await?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        loop {
            let n = src.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await?;
            done += n as u64;
            progress(done, total);
        }
        dst.shutdown().await?;
        Ok(())
    }

    /// Brings a file from the server to this computer.
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        progress: impl Fn(u64, u64) + Send,
    ) -> anyhow::Result<()> {
        let sftp = self.sftp().await?;
        let total = sftp.metadata(remote).await?.size.unwrap_or(0);
        let mut src = sftp.open(remote).await?;
        let mut dst = tokio::fs::File::create(local).await?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        loop {
            let n = src.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await?;
            done += n as u64;
            progress(done, total);
        }
        dst.flush().await?;
        Ok(())
    }

    /// Opens a login shell on a pseudo-terminal, for the Terminal app.
    pub async fn open_shell(
        &self,
        cols: u16,
        rows: u16,
        start_dir: Option<String>,
    ) -> anyhow::Result<Shell> {
        let channel = self.inner.handle.channel_open_session().await?;
        channel
            .request_pty(false, "xterm-256color", cols as u32, rows as u32, 0, 0, &[])
            .await?;
        channel.request_shell(true).await?;
        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<ShellInput>();
        let (out_tx, out_rx) = mpsc::unbounded_channel::<ShellEvent>();
        if let Some(dir) = start_dir {
            let _ = in_tx.send(ShellInput::Data(
                format!(" cd {} && clear\r", sh_quote(&dir)).into_bytes(),
            ));
        }
        tokio::spawn(async move {
            let (mut read, write) = channel.split();
            loop {
                tokio::select! {
                    msg = read.wait() => match msg {
                        Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                            if out_tx.send(ShellEvent::Output(data.to_vec())).is_err() { break; }
                        }
                        Some(ChannelMsg::ExitStatus { exit_status }) => {
                            let _ = out_tx.send(ShellEvent::Exited(Some(exit_status)));
                        }
                        Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                            let _ = out_tx.send(ShellEvent::Closed);
                            break;
                        }
                        _ => {}
                    },
                    input = in_rx.recv() => match input {
                        Some(ShellInput::Data(bytes)) => {
                            if write.data_bytes(bytes).await.is_err() { break; }
                        }
                        Some(ShellInput::Resize { cols, rows }) => {
                            let _ = write.window_change(cols as u32, rows as u32, 0, 0).await;
                        }
                        Some(ShellInput::Close) | None => {
                            let _ = write.eof().await;
                            let _ = write.close().await;
                            break;
                        }
                    }
                }
            }
        });
        Ok(Shell {
            input: in_tx,
            output: Some(out_rx),
        })
    }
}

fn key_error(e: russh::keys::Error) -> ConnectError {
    let s = e.to_string();
    if s.to_lowercase().contains("encrypted") || s.to_lowercase().contains("password") {
        ConnectError::Key(
            "the key is locked with a passphrase; type it in the passphrase box".into(),
        )
    } else {
        ConnectError::Key(s)
    }
}

pub enum ShellInput {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Close,
}

#[derive(Debug)]
pub enum ShellEvent {
    Output(Vec<u8>),
    Exited(Option<u32>),
    Closed,
}

/// A live shell. Send keys with [`Shell::send`]; take the output stream once
/// with [`Shell::take_output`].
pub struct Shell {
    input: mpsc::UnboundedSender<ShellInput>,
    output: Option<mpsc::UnboundedReceiver<ShellEvent>>,
}

impl Shell {
    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(ShellInput::Data(bytes.into()));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.input.send(ShellInput::Resize { cols, rows });
    }

    pub fn close(&self) {
        let _ = self.input.send(ShellInput::Close);
    }

    pub fn take_output(&mut self) -> Option<mpsc::UnboundedReceiver<ShellEvent>> {
        self.output.take()
    }
}

#[derive(Debug)]
pub enum ProcessEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exited(Option<u32>),
    Closed,
}

/// A port on the server, reachable on this computer. See [`Session::forward`].
pub struct Forward {
    pub port: u16,
    task: tokio::task::AbortHandle,
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A running command started with [`Session::spawn`].
pub struct Spawned {
    input: mpsc::UnboundedSender<ShellInput>,
    output: Option<mpsc::UnboundedReceiver<ProcessEvent>>,
}

impl Spawned {
    pub fn send(&self, bytes: impl Into<Vec<u8>>) -> bool {
        self.input.send(ShellInput::Data(bytes.into())).is_ok()
    }

    /// Closes standard input and the channel. The program on the server gets
    /// end-of-file and usually stops.
    pub fn close(&self) {
        let _ = self.input.send(ShellInput::Close);
    }

    pub fn take_output(&mut self) -> Option<mpsc::UnboundedReceiver<ProcessEvent>> {
        self.output.take()
    }
}

impl Drop for Spawned {
    fn drop(&mut self) {
        let _ = self.input.send(ShellInput::Close);
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.input.send(ShellInput::Close);
    }
}
