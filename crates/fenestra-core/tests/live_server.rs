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
