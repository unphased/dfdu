#![cfg(unix)]
use dfdu_peer::{Peer, Role};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    time::{Duration, Instant},
};

#[test]
fn ssh_child() {
    if std::env::var_os("DFDU_PEER_SSH_TEST").is_none() {
        return;
    }
    let slave = Peer::start(vec![]).unwrap();
    let master = Peer::start(vec![]).unwrap();
    master
        .bind(
            &format!("testhost:{}", slave.id()),
            dfdu_peer::DEFAULT_REMOTE_BIN,
        )
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while master.status().role != Role::Master || slave.status().role != Role::Slave {
        assert!(
            Instant::now() < until,
            "master {:?}; events {:?}",
            master.status(),
            master.events().try_iter().collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    master.unbind();
    while slave.status().role != Role::Unbound {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn ssh_failure_child() {
    let Ok(expected) = std::env::var("DFDU_PEER_SSH_FAILURE") else {
        return;
    };
    let master = Peer::start(vec![]).unwrap();
    master
        .bind("testhost:deadbeef", dfdu_peer::DEFAULT_REMOTE_BIN)
        .unwrap();
    let message = match master
        .events()
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
    {
        dfdu_peer::Event::Error(message) => message,
        other => panic!("expected connection error, got {other:?}"),
    };
    assert!(message.contains("testhost"), "{message}");
    assert!(
        message.find(&expected).is_some_and(|offset| offset < 100),
        "failure must precede banner noise: {message}"
    );
    assert!(!message.chars().any(char::is_control), "{message:?}");
    assert!(message.len() < 10_000, "diagnostic must be bounded");
    assert_eq!(master.status().role, Role::Unbound);
}

#[test]
fn ssh_failures_surface_diagnostics() {
    let dir = std::path::PathBuf::from(format!("/tmp/dpssh-errors-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("ssh");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    for (body, expected) in [
        (
            "printf 'Permission denied (publickey).\\n' >&2; exit 255",
            "Permission denied (publickey).",
        ),
        (
            "printf 'ssh: connect to host testhost port 22: Connection refused\\n' >&2; exit 255",
            "Connection refused",
        ),
        (
            "printf 'sh: /home/user/.local/bin/dfdu: No such file or directory\\n' >&2; exit 127",
            "No such file or directory",
        ),
        ("IFS= read -r hello; exit 42", "peer closed"),
        (
            "printf '%0200d\\n' 0 >&2; IFS= read -r hello; printf '%s\\n' '{\"bye\":{\"reason\":\"peer is already bound\"}}'",
            "peer is already bound",
        ),
        (
            "exec 1>&-; sleep 0.03; printf 'Permission denied after stdout closed\\n' >&2; exit 255",
            "Permission denied after stdout closed",
        ),
        (
            "i=0; while [ $i -lt 4096 ]; do printf '%064d\\n' 0 >&2; i=$((i+1)); done; printf '\\033Permission denied\\r\\nRetry with a key.\\n' >&2; exit 255",
            "Retry with a key. Permission denied",
        ),
    ] {
        fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ssh_failure_child", "--nocapture"])
            .env("HOME", &dir)
            .env("DFDU_SSH", &script)
            .env("DFDU_PEER_SSH_FAILURE", expected)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{expected}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ssh_command_and_bidirectional_stdio() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("skipped: python3 unavailable");
        return;
    }
    let dir = std::path::PathBuf::from(format!("/tmp/dpssh-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("ssh");
    fs::write(
        &script,
        r#"#!/usr/bin/env python3
import os,sys,socket,select,shlex,json
os.write(2, b'notice: test banner\n' * 8192)
assert sys.argv[1:5] == ['-T','-o','BatchMode=yes','testhost'],sys.argv
command = shlex.split(sys.argv[5])
assert command[0] == '$HOME/.local/bin/dfdu',command
assert command[1] == 'peer-attach',command
s=socket.socket(socket.AF_UNIX)
s.connect(os.path.join(os.environ['HOME'],'.local/state/dfdu/peers',command[2]+'.sock'))
while True:
    ready,_,_=select.select([s,sys.stdin.buffer],[],[])
    for source in ready:
        data=s.recv(4096) if source is s else os.read(0,4096)
        if not data: sys.exit(0)
        if source is s: os.write(1,data)
        else: s.sendall(data)
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "ssh_child", "--nocapture"])
        .env("HOME", &dir)
        .env("DFDU_SSH", &script)
        .env("DFDU_PEER_SSH_TEST", "1")
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
