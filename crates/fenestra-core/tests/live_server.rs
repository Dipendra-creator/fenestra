//! Runs against a real SSH server when these are set (CI starts one):
//!
//! FENESTRA_TEST_HOST, FENESTRA_TEST_PORT, FENESTRA_TEST_USER,
//! FENESTRA_TEST_KEY (a private key file), FENESTRA_TEST_PASSWORD (optional).
//!
//! Without them every test here returns at once.

use std::time::Duration;

use fenestra_core::{Auth, ConnectError, ConnectOptions, Engine, Server, Session};

struct Target {
    host: String,
    port: u16,
    user: String,
    key: String,
    password: Option<String>,
}

fn target() -> Option<Target> {
    Some(Target {
        host: std::env::var("FENESTRA_TEST_HOST").ok()?,
        port: std::env::var("FENESTRA_TEST_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(22),
        user: std::env::var("FENESTRA_TEST_USER").ok()?,
        key: std::env::var("FENESTRA_TEST_KEY").ok()?,
        password: std::env::var("FENESTRA_TEST_PASSWORD").ok(),
    })
}

fn opts(t: &Target, auth: Auth) -> ConnectOptions {
    ConnectOptions::new(&t.host, t.port, &t.user, auth)
}

async fn connect(t: &Target) -> Session {
    let mut o = opts(
        t,
        Auth::KeyFile {
            path: t.key.clone().into(),
            passphrase: None,
        },
    );
    o.accept_new_host = true;
    Session::connect(o).await.expect("connect with key")
}

#[test]
fn host_keys_are_checked() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let key = Auth::KeyFile {
            path: t.key.clone().into(),
            passphrase: None,
        };
        // A server we have never seen is refused until the person says yes.
        let err = Session::connect(opts(&t, key.clone()))
            .await
            .err()
            .expect("refused");
        let fp = match err {
            ConnectError::UnknownHost { fingerprint } => fingerprint,
            other => panic!("expected UnknownHost, got {other}"),
        };
        assert!(fp.starts_with("SHA256:"), "{fp}");
        // The trusted fingerprint lets us in.
        let mut o = opts(&t, key.clone());
        o.known_fingerprint = Some(fp.clone());
        let s = Session::connect(o).await.expect("known host");
        assert_eq!(s.fingerprint(), fp);
        s.disconnect().await;
        // A different fingerprint is a stop.
        let mut o = opts(&t, key);
        o.known_fingerprint = Some("SHA256:not-the-real-one".into());
        match Session::connect(o).await {
            Err(ConnectError::HostKeyChanged { got, .. }) => assert_eq!(got, fp),
            Err(e) => panic!("expected HostKeyChanged, got {e}"),
            Ok(_) => panic!("expected HostKeyChanged, but it connected"),
        }
    });
}

#[test]
fn wrong_password_is_refused_and_right_one_works() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let mut o = opts(&t, Auth::Password("definitely-wrong".into()));
        o.accept_new_host = true;
        assert!(matches!(
            Session::connect(o).await,
            Err(ConnectError::AuthFailed)
        ));
        if let Some(pw) = &t.password {
            let mut o = opts(&t, Auth::Password(pw.clone()));
            o.accept_new_host = true;
            let s = Session::connect(o).await.expect("password");
            assert!(s.exec("true").await.unwrap().ok());
        }
    });
}

#[test]
fn runs_commands_and_reads_the_system() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let out = s.exec("echo hi; echo oops >&2; exit 3").await.unwrap();
        assert_eq!(out.stdout.trim(), "hi");
        assert_eq!(out.stderr.trim(), "oops");
        assert_eq!(out.status, Some(3));

        let server = Server::open(s.clone()).await.unwrap();
        assert_eq!(server.info.user, t.user);
        assert!(server.info.cpu_count >= 1);
        assert!(!server.info.kernel.is_empty());
        assert!(server.home.starts_with('/'));

        let a = server.sample().await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let b = server.sample().await.unwrap();
        assert!(a.mem_total > 0);
        assert!(b.cpu.0 >= a.cpu.0);
        let procs = server.processes().await.unwrap();
        assert!(procs.iter().any(|p| p.name.contains("sshd")), "sshd in ps");
        assert!(!server.disks().await.unwrap().is_empty());
        s.disconnect().await;
    });
}

#[test]
fn files_round_trip() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let home = s.home().await.unwrap();
        let dir = format!("{home}/fenestra test {}", std::process::id());
        s.mkdir(&dir).await.unwrap();
        let file = format!("{dir}/note's.txt");
        s.write_file(&file, b"hello from fenestra\n").await.unwrap();
        assert_eq!(
            s.read_file(&file, 1024).await.unwrap(),
            b"hello from fenestra\n"
        );
        assert!(s.read_file(&file, 4).await.is_err(), "size limit");

        let list = s.list_dir(&dir).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "note's.txt");
        assert_eq!(list[0].size, 20);

        let renamed = format!("{dir}/renamed.txt");
        s.rename(&file, &renamed).await.unwrap();
        let sub = format!("{dir}/sub");
        s.mkdir(&sub).await.unwrap();
        s.copy_into(std::slice::from_ref(&renamed), &sub)
            .await
            .unwrap();
        assert!(s.exists(&format!("{sub}/renamed.txt")).await.unwrap());

        let listed = s.list_dir(&dir).await.unwrap();
        assert!(listed[0].is_dir(), "folders first");

        let local = std::env::temp_dir().join(format!("fenestra-dl-{}", std::process::id()));
        s.download(&renamed, &local, |_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(&local).unwrap(), b"hello from fenestra\n");
        let up = format!("{dir}/uploaded.txt");
        s.upload(&local, &up, |_, _| {}).await.unwrap();
        assert_eq!(s.stat(&up).await.unwrap().size, 20);
        let _ = std::fs::remove_file(local);

        s.remove(std::slice::from_ref(&dir)).await.unwrap();
        assert!(!s.exists(&dir).await.unwrap());
        assert!(s.remove(&["/etc".into()]).await.is_err(), "guarded");
        s.disconnect().await;
    });
}

#[test]
fn shell_echoes() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let mut shell = s.open_shell(80, 24, None).await.unwrap();
        let mut rx = shell.take_output().unwrap();
        shell.send(b"echo fenestra-$((40+2))\r".to_vec());
        shell.resize(100, 30);
        let mut seen = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !seen.contains("fenestra-42") {
            let msg = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("output in time");
            if let Some(fenestra_core::ShellEvent::Output(b)) = msg {
                seen.push_str(&String::from_utf8_lossy(&b));
            }
        }
        shell.send(b"exit\r".to_vec());
        s.disconnect().await;
    });
}

#[test]
fn archives_round_trip() {
    use fenestra_core::archive::Format;
    use fenestra_core::extras::ToolCache;
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let server = Server::open(s.clone()).await.unwrap();
        let cache = ToolCache::default();
        let base = format!("{}/fenestra-archive-test", server.home);
        s.exec(&format!(
            "rm -rf {base}; mkdir -p '{base}/site/css' && printf hello > '{base}/site/index.html' && printf body > '{base}/site/css/main.css' && printf x > '{base}/read me.txt'"
        ))
        .await
        .unwrap();
        let tools = server.archive_tools(&cache).await.unwrap();
        let mut formats = vec![Format::TarGz];
        if tools.zip && tools.unzip {
            formats.push(Format::Zip);
        }
        if tools.seven.is_some() {
            formats.push(Format::SevenZip);
        }
        for f in formats {
            let names = vec!["site".to_string(), "read me.txt".to_string()];
            let out = server
                .compress(&cache, &base, &names, "bundle", f)
                .await
                .unwrap_or_else(|e| panic!("{f:?}: {e}"));
            assert!(out.ends_with(f.extension()), "{out}");
            let entries = server.list_archive(&cache, &out).await.unwrap();
            let top = fenestra_core::archive::children(&entries, "");
            let top_names: Vec<_> = top.iter().map(|e| e.name().to_string()).collect();
            assert_eq!(top_names, ["site", "read me.txt"], "{f:?}");
            assert!(top[0].is_dir);
            let inner = fenestra_core::archive::children(&entries, "site");
            assert!(inner.iter().any(|e| e.path == "site/index.html" && e.size == 5));
            // Extract all goes into a new folder named after the archive.
            let dest = server.extract_all(&cache, &out).await.unwrap();
            assert!(dest.ends_with("/bundle"), "{dest}");
            let got = s.read_file(&format!("{dest}/site/css/main.css"), 100).await.unwrap();
            assert_eq!(got, b"body");
            // Copying one item out puts it straight into the target folder.
            let pick = format!("{base}/pick");
            s.mkdir(&pick).await.unwrap();
            server
                .extract_items(&cache, &out, &[("site/index.html".into(), false)], &pick)
                .await
                .unwrap();
            assert_eq!(s.read_file(&format!("{pick}/index.html"), 100).await.unwrap(), b"hello");
            server
                .extract_items(&cache, &out, &[("site/css".into(), true)], &pick)
                .await
                .unwrap();
            assert_eq!(s.read_file(&format!("{pick}/css/main.css"), 100).await.unwrap(), b"body");
            assert!(!s.exists(&format!("{pick}/.fenestra-extract")).await.unwrap());
            s.exec(&format!("rm -rf '{base}/pick' '{dest}' '{out}'")).await.unwrap();
        }
        s.exec(&format!("rm -rf {base}")).await.unwrap();
        s.disconnect().await;
    });
}

#[test]
fn recycle_bin_round_trip() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let server = Server::open(s.clone()).await.unwrap();
        let p = format!("{}/fenestra trash test.txt", server.home);
        s.write_file(&p, b"keep me").await.unwrap();
        server.trash(std::slice::from_ref(&p)).await.unwrap();
        assert!(!s.exists(&p).await.unwrap());
        assert!(server.trash_has_items().await);
        let items = server.list_trash().await.unwrap();
        let item = items
            .iter()
            .find(|i| i.original == p)
            .expect("in the bin")
            .clone();
        assert_eq!(item.size, 7);
        server.restore(std::slice::from_ref(&item)).await.unwrap();
        assert_eq!(s.read_file(&p, 100).await.unwrap(), b"keep me");
        server.trash(std::slice::from_ref(&p)).await.unwrap();
        let item = server
            .list_trash()
            .await
            .unwrap()
            .into_iter()
            .find(|i| i.original == p)
            .unwrap();
        server
            .delete_from_trash(std::slice::from_ref(&item.id))
            .await
            .unwrap();
        assert!(!server
            .list_trash()
            .await
            .unwrap()
            .iter()
            .any(|i| i.original == p));
        assert!(server.trash(&["/etc".to_string()]).await.is_err());
        s.disconnect().await;
    });
}

/// Needs FENESTRA_TEST_SUDO=1 and a user who may use sudo with the password
/// in FENESTRA_TEST_PASSWORD.
#[test]
fn sudo_password_is_asked_for_and_kept_in_memory() {
    let Some(t) = target() else { return };
    if std::env::var("FENESTRA_TEST_SUDO").is_err() {
        return;
    }
    let pw = t.password.clone().expect("FENESTRA_TEST_PASSWORD");
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        s.exec("sudo -k").await.unwrap();
        let err = s.exec_admin("id -u", false).await.expect_err("asks");
        assert!(err.is::<fenestra_core::SudoPasswordNeeded>(), "{err}");
        let err = s.set_sudo_password("not-it").await.expect_err("wrong");
        assert!(err.is::<fenestra_core::SudoPasswordWrong>(), "{err}");
        s.set_sudo_password(&pw).await.unwrap();
        assert!(s.has_sudo_password());
        let out = s.exec_admin("id -u", false).await.unwrap();
        assert_eq!(out.stdout.trim(), "0");
        s.disconnect().await;
    });
}

#[test]
fn spawned_programs_stream_lines() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let mut p = s
            .spawn("while IFS= read -r l; do echo \"got:$l\"; done")
            .await
            .unwrap();
        let mut rx = p.take_output().unwrap();
        p.send(b"one\ntwo\n".to_vec());
        let mut text = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !text.contains("got:two") {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(fenestra_core::ProcessEvent::Stdout(b))) => {
                    text.push_str(&String::from_utf8_lossy(&b))
                }
                Ok(Some(_)) => {}
                _ => panic!("no output: {text}"),
            }
        }
        assert_eq!(text, "got:one\ngot:two\n");
        p.close();
        s.disconnect().await;
    });
}

/// The two Claude Code tests share the stand-in's sign-in marker, so they
/// take turns.
static CLAUDE_CODE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Talks to a stand-in for Claude Code (tools/fake-claude.py, installed as
/// `claude` for the test user) over the same protocol as the real one.
#[test]
fn claude_code_protocol_round_trip() {
    let _turn = CLAUDE_CODE.lock().unwrap_or_else(|e| e.into_inner());
    use fenestra_core::claude_code::{self, CcEvent, CcSession, StartOptions};
    let Some(t) = target() else { return };
    if std::env::var("FENESTRA_TEST_FAKE_CLAUDE").is_err() {
        return;
    }
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let home = s.home().await.unwrap();
        let installed = claude_code::detect(&s)
            .await
            .unwrap()
            .expect("claude found");
        assert!(installed.version.contains("fake"), "{installed:?}");
        // Signed out first: the stand-in says so, like the real one.
        s.exec("rm -f ~/.fake-claude-signed-in").await.unwrap();
        assert_eq!(
            claude_code::auth_status(&s, &installed.path).await.unwrap(),
            claude_code::Auth::SignedOut
        );
        // Signing in on the server is noticed with no restart.
        s.exec("touch ~/.fake-claude-signed-in").await.unwrap();
        assert_eq!(
            claude_code::auth_status(&s, &installed.path).await.unwrap(),
            claude_code::Auth::SignedIn
        );
        let opts = StartOptions {
            dir: home,
            ..Default::default()
        };
        let (mut cc, mut rx) = CcSession::start(&s, &installed.path, &opts).await.unwrap();
        assert!(cc.say("how is the disk?"));
        let mut seen_text = false;
        let mut finished = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !finished {
            let ev = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("in time")
                .expect("event");
            match ev {
                CcEvent::Text(t) if t.contains("how is the disk") => seen_text = true,
                CcEvent::Permission {
                    request_id,
                    input,
                    title,
                    ..
                } => {
                    assert_eq!(title, "Run: df -h /");
                    cc.answer(&request_id, true, &input);
                }
                CcEvent::ToolResult { ok, output, .. } => {
                    assert!(ok);
                    assert!(
                        output.contains("Filesystem") || output.contains("Size"),
                        "{output}"
                    );
                }
                CcEvent::Finished { ok, .. } => {
                    assert!(ok);
                    finished = true;
                }
                _ => {}
            }
        }
        assert!(seen_text);
        cc.close();
        s.disconnect().await;
    });
}

/// The assistant thinking through Claude Code (the stand-in) with no API
/// key: it signs in on the server, calls Fenestra's desktop tools over the
/// in-process MCP server, and a signed-out Claude Code gives a plain message.
#[test]
fn claude_code_as_the_brain() {
    let _turn = CLAUDE_CODE.lock().unwrap_or_else(|e| e.into_inner());
    use fenestra_core::ai::{AgentEvent, CodeAgent, DesktopCommand, Persona};
    use fenestra_core::claude_code;
    let Some(t) = target() else { return };
    if std::env::var("FENESTRA_TEST_FAKE_CLAUDE").is_err() {
        return;
    }
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let session = connect(&t).await;
        let server = Server::open(session.clone()).await.unwrap();
        let home = server.home.clone();
        let found = claude_code::detect(&server.session).await.unwrap().unwrap();
        let persona = Persona::Assistant {
            name: "Atlas".into(),
            person: None,
            claude_code: None,
            work_dir: home.clone(),
        };

        // Signed out: a plain message, no crash.
        server
            .session
            .exec("rm -f ~/.fake-claude-signed-in")
            .await
            .unwrap();
        let mut brain = CodeAgent::new(&found.path, &server, persona.clone(), home.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        brain.turn(&server, "hello".into(), &tx).await;
        let mut failed = None;
        while let Ok(ev) = rx.try_recv() {
            if let AgentEvent::Failed(m) = ev {
                failed = Some(m);
            }
        }
        let failed = failed.expect("a failure");
        assert!(failed.contains("isn't signed in"), "{failed}");

        // Signed in: the desktop tool comes back to Fenestra.
        server
            .session
            .exec("touch ~/.fake-claude-signed-in")
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let run = brain.turn(&server, "set up my workspace".into(), &tx);
        let watch = async {
            let mut opened = false;
            let mut text = String::new();
            loop {
                match rx.recv().await {
                    Some(AgentEvent::Desktop { command, reply }) => {
                        if let DesktopCommand::OpenApp { app, .. } = command {
                            assert_eq!(app, "terminal");
                            opened = true;
                        }
                        let _ = reply.send("Opened Terminal.".into());
                    }
                    Some(AgentEvent::Text(t)) => text.push_str(&t),
                    Some(AgentEvent::Approve { reply, .. }) => {
                        let _ = reply.send(true);
                    }
                    Some(AgentEvent::Done) => return (opened, text),
                    Some(AgentEvent::Failed(m)) => panic!("failed: {m}"),
                    Some(_) => {}
                    None => return (opened, text),
                }
            }
        };
        let (_, (opened, text)) =
            tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(run, watch) })
                .await
                .expect("in time");
        assert!(opened, "open_app wasn't called");
        assert!(text.contains("Terminal is open"), "{text}");
        brain.clear();
        server
            .session
            .exec("rm -f ~/.fake-claude-signed-in")
            .await
            .unwrap();
        session.disconnect().await;
    });
}

#[test]
fn checks_for_wine_and_reads_program_headers() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        // Whatever the server has, the probe answers for every tool.
        let out = s.exec(fenestra_core::wine::tools_probe()).await.unwrap();
        for name in ["wine", "wine32", "Xvfb", "ffmpeg", "xdotool"] {
            assert!(
                out.stdout
                    .lines()
                    .any(|l| l.starts_with(&format!("{name} "))),
                "{name} missing from {:?}",
                out.stdout
            );
        }
        // A Linux program isn't a Windows one.
        let head = s
            .exec(&fenestra_core::wine::head_command("/bin/ls"))
            .await
            .unwrap()
            .into_result()
            .unwrap();
        let bytes = fenestra_core::wine::parse_hex(&head);
        assert_eq!(&bytes[..4], b"\x7fELF");
        assert_eq!(fenestra_core::wine::parse_pe(&bytes), None);
        // Where Wine is installed, a Windows program it ships reads as one.
        let tools = fenestra_core::wine::parse_tools(&out.stdout);
        let notepad = "/usr/lib/x86_64-linux-gnu/wine/x86_64-windows/notepad.exe";
        if tools.wine && s.exists(notepad).await.unwrap_or(false) {
            let head = s
                .exec(&fenestra_core::wine::head_command(notepad))
                .await
                .unwrap()
                .into_result()
                .unwrap();
            let pe = fenestra_core::wine::parse_pe(&fenestra_core::wine::parse_hex(&head)).unwrap();
            assert_eq!(pe.arch, fenestra_core::wine::Arch::X64);
            assert_eq!(pe.subsystem, fenestra_core::wine::Subsystem::Windows);
        }
        s.disconnect().await;
    });
}

#[test]
fn finds_web_apps_and_reaches_them_over_ssh() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        use fenestra_core::webapps;
        let s = connect(&t).await;
        // A tiny web app on the server, on a port only the server can reach.
        let port = 18000 + (std::process::id() % 1000) as u16;
        let mut app = s
            .spawn(&format!(
                "mkdir -p /tmp/fen-web-{port} && cd /tmp/fen-web-{port} && \
                 printf '<html><head><title>Test Admin Panel</title></head></html>' > index.html && \
                 exec python3 -m http.server {port} --bind 127.0.0.1"
            ))
            .await
            .unwrap();
        let _out = app.take_output();
        tokio::time::sleep(Duration::from_secs(2)).await;

        let found = s.exec(&webapps::discover_command()).await.unwrap();
        let found = webapps::parse_found(&found.stdout);
        assert!(found.ports.contains(&port), "{:?}", found.ports);
        assert!(!found.ports.contains(&0));
        let asks = webapps::asks(&found);
        let answers = s.exec(&webapps::probe_command(&asks)).await.unwrap();
        let answers = webapps::parse_answers(&answers.stdout);
        let apps = webapps::build(&found, &answers);
        let ours = apps
            .iter()
            .find(|a| a.id == format!("port:{port}"))
            .unwrap_or_else(|| panic!("{apps:#?}"));
        assert_eq!(ours.name, "Test Admin Panel");
        assert!(ours.panel);
        assert_eq!(ours.url, format!("http://127.0.0.1:{port}/"));
        if std::env::var("FENESTRA_TEST_WEBAPPS").is_ok() {
            eprintln!("{apps:#?}");
        }

        // Reached from this computer through the SSH connection.
        let fwd = s.forward("127.0.0.1", port).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", fwd.port)).await.unwrap();
        c.write_all(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n").await.unwrap();
        let mut body = String::new();
        tokio::time::timeout(Duration::from_secs(10), c.read_to_string(&mut body))
            .await
            .unwrap()
            .unwrap();
        assert!(body.contains("Test Admin Panel"), "{body}");
        drop(fwd);
        app.close();
        let _ = s.exec(&format!("rm -rf /tmp/fen-web-{port}")).await;
        s.disconnect().await;
    });
}

#[test]
fn shows_a_page_from_the_server() {
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        use fenestra_core::stream::{self, Input, Meta, Program, Screen};
        let s = connect(&t).await;
        let probe = s.exec(&stream::viewer_probe()).await.unwrap();
        if !probe.stdout.contains("viewer yes") {
            // The page viewer isn't installed on this server.
            s.disconnect().await;
            return;
        }
        let port = 19000 + (std::process::id() % 1000) as u16;
        let mut app = s
            .spawn(&format!(
                "mkdir -p /tmp/fen-page-{port} && cd /tmp/fen-page-{port} && \
                 printf '<html><head><title>Hello Page</title></head><body style=\"background:#123456\">Hi</body></html>' > index.html && \
                 exec python3 -m http.server {port} --bind 127.0.0.1"
            ))
            .await
            .unwrap();
        let _out = app.take_output();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let script = stream::session_script(
            &Program::Page {
                url: format!("http://127.0.0.1:{port}/"),
            },
            Screen {
                display: stream::pick_display(),
                width: 640,
                height: 480,
                fps: 10,
                scale: 1.0,
            },
        );
        let mut p = s
            .spawn(&format!("bash -c {}", fenestra_core::quote::sh_quote(&script)))
            .await
            .unwrap();
        let mut out = p.take_output().unwrap();
        let mut frames = stream::Frames::default();
        let mut metas = stream::MetaLines::default();
        let (mut size, mut title, mut pictures, mut resized) = (None, None, 0, false);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
        while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, out.recv()).await {
            match ev {
                fenestra_core::ssh::ProcessEvent::Stdout(b) => pictures += frames.push(&b).len(),
                fenestra_core::ssh::ProcessEvent::Stderr(b) => {
                    let (found, other) = metas.push(&b);
                    if !other.is_empty() {
                        eprintln!("viewer: {other}");
                    }
                    for m in found {
                        match m {
                            Meta::Size(w, h) => size = Some((w, h)),
                            Meta::Title(t) => title = Some(t),
                            _ => {}
                        }
                    }
                }
                other => {
                    eprintln!("ended: {other:?}");
                    break;
                }
            }
            if title.as_deref() == Some("Hello Page") && pictures > 3 && !resized {
                p.send(format!("{}\n", Input::Resize { width: 500, height: 400 }.line().unwrap()));
                resized = true;
            }
            if resized && size == Some((500, 400)) && pictures > 6 {
                break;
            }
        }
        assert_eq!(title.as_deref(), Some("Hello Page"));
        assert_eq!(size, Some((500, 400)));
        assert!(pictures > 6);
        p.close();
        app.close();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = s.exec(&format!("rm -rf /tmp/fen-page-{port}")).await;
        s.disconnect().await;
    });
}

#[test]
fn scheduled_tasks_round_trip() {
    use fenestra_core::schedule::{self, When};
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let original = s.exec(schedule::read_command()).await.unwrap().stdout;
        if original.trim() == "nocron" {
            return;
        }
        let fp = schedule::fingerprint(&original);
        let new = schedule::add(
            &original,
            "Fenestra test",
            &When::Daily { hour: 4, minute: 7 },
            "echo 100% done",
        )
        .unwrap();
        let out = s
            .exec_input(&schedule::write_command(&fp), new.as_bytes())
            .await
            .unwrap();
        assert!(!out.stdout.contains("changed"), "{out:?}");
        let now = s.exec(schedule::read_command()).await.unwrap().stdout;
        let jobs = schedule::parse_crontab(&now);
        let job = jobs
            .iter()
            .find(|j| j.name == "Fenestra test")
            .expect("added");
        assert_eq!(job.command, "echo 100% done");
        assert_eq!(job.when, When::Daily { hour: 4, minute: 7 });
        // A write based on the old copy is refused.
        let stale = s
            .exec_input(&schedule::write_command(&fp), b"")
            .await
            .unwrap();
        assert!(stale.stdout.contains("changed"));
        // Put it back as it was.
        let restore = if original.is_empty() {
            s.exec("crontab -r").await.unwrap()
        } else {
            s.exec_input(
                &schedule::write_command(&schedule::fingerprint(&now)),
                original.as_bytes(),
            )
            .await
            .unwrap()
        };
        assert!(restore.ok(), "{restore:?}");
        let back = s.exec(schedule::read_command()).await.unwrap().stdout;
        assert_eq!(back, original);
        s.disconnect().await;
    });
}

#[test]
fn reads_the_journal() {
    use fenestra_core::events;
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        if let (Some(pw), Ok(_)) = (&t.password, std::env::var("FENESTRA_TEST_SUDO")) {
            s.set_sudo_password(pw).await.unwrap();
        }
        let sum = s.exec_admin(&events::summary_command(), false).await;
        let Ok(sum) = sum else { return };
        let sum = events::parse_summary(&sum.stdout);
        if !sum.has_journal {
            return;
        }
        let out = s
            .exec_admin(&events::command(&events::Query::default()), false)
            .await
            .unwrap();
        let list = events::parse(&out.stdout);
        assert!(!list.is_empty(), "{}", out.stdout);
        assert!(
            list.windows(2).all(|w| w[0].micros >= w[1].micros),
            "newest first"
        );
        s.disconnect().await;
    });
}

#[test]
fn measures_folders_and_lists_containers() {
    use fenestra_core::{cleanup, containers};
    let Some(t) = target() else { return };
    let engine = Engine::new().unwrap();
    engine.block_on(async {
        let s = connect(&t).await;
        let home = s.exec("printf %s \"$HOME\"").await.unwrap().stdout;
        let out = s.exec(&cleanup::sizes_command(&home)).await.unwrap();
        let (total, list) = cleanup::parse_sizes(&out.stdout, &home);
        assert!(total > 0, "{}", out.stdout);
        assert!(list.iter().all(|f| f.bytes <= total));
        let cache = s.exec(cleanup::user_cache_command()).await.unwrap();
        assert!(cache.stdout.starts_with("cache"));
        // Docker may be missing or out of reach; the listing still parses.
        let out = s.exec(containers::list_command()).await.unwrap();
        let _ = containers::parse_list(&out.stdout);
        s.disconnect().await;
    });
}
