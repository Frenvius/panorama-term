use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chat_session::relay::{attach, launch, RelayClient, RelayFrame, RelayLaunch, RelayTarget};
use serde_json::json;

fn echo_program() -> (&'static str, Vec<String>) {
    if cfg!(windows) {
        let script = "while (($l = [Console]::In.ReadLine()) -ne $null) { if ($l -eq 'quit') { exit 3 }; [Console]::Out.WriteLine('echo ' + $l) }";
        ("powershell", vec!["-NoProfile".into(), "-Command".into(), script.into()])
    } else {
        let script = "while read -r l; do [ \"$l\" = quit ] && exit 3; echo \"echo $l\"; done";
        ("sh", vec!["-c".into(), script.into()])
    }
}

fn start(name: &str) -> (RelayClient, PathBuf) {
    let dir = std::env::temp_dir().join(format!("panorama-relay-{name}-{}", std::process::id()));
    let record = dir.join("session.json");
    let (program, args) = echo_program();
    let client = launch(RelayLaunch {
        target: RelayTarget {
            relay_exe: env!("CARGO_BIN_EXE_panorama-cli").into(),
            record: record.clone(),
            token: "secret".into(),
        },
        program: program.into(),
        args,
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        strip_env: Vec::new(),
    })
    .unwrap();
    (client, record)
}

fn say(client: &RelayClient, text: &str) {
    let mut input = client.handle.input();
    writeln!(input, "{text}").unwrap();
    input.flush().unwrap();
}

fn output(client: &mut RelayClient) -> (u64, String) {
    match client.frames.next_frame().unwrap() {
        Some(RelayFrame::Output { seq, line }) => (seq, line),
        other => panic!("expected output, got {other:?}"),
    }
}

fn wait_until_removed(record: &PathBuf) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while record.exists() {
        assert!(Instant::now() < deadline, "the relay did not stop");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(record.parent().unwrap());
}

#[test]
fn a_new_client_continues_after_the_last_committed_line() {
    let (mut first, record) = start("resume");
    say(&first, "one");
    assert_eq!(output(&mut first), (1, "echo one".into()));
    say(&first, "two");
    assert_eq!(output(&mut first), (2, "echo two".into()));
    first.handle.commit(1, json!({ "busy": true })).unwrap();
    say(&first, "three");
    drop(first);

    let mut second = attach(&record).unwrap();
    assert_eq!(second.state, json!({ "busy": true }));
    assert_eq!(output(&mut second), (2, "echo two".into()));
    assert_eq!(output(&mut second), (3, "echo three".into()));
    say(&second, "four");
    assert_eq!(output(&mut second), (4, "echo four".into()));
    second.handle.kill().unwrap();
    wait_until_removed(&record);
}

#[test]
fn an_exit_with_no_client_is_reported_to_the_next_one() {
    let (first, record) = start("exit");
    say(&first, "bye");
    say(&first, "quit");
    drop(first);
    std::thread::sleep(Duration::from_secs(2));

    let mut second = attach(&record).unwrap();
    assert_eq!(output(&mut second), (1, "echo bye".into()));
    match second.frames.next_frame().unwrap() {
        Some(RelayFrame::Exit(exit)) => assert_eq!(exit.code, Some(3)),
        other => panic!("expected the exit, got {other:?}"),
    }
    second.handle.release().unwrap();
    wait_until_removed(&record);
}

#[test]
fn a_quiet_program_keeps_its_client() {
    let (mut client, record) = start("quiet");
    std::thread::scope(|scope| {
        let handle = client.handle.clone();
        scope.spawn(move || {
            std::thread::sleep(Duration::from_secs(6));
            let mut input = handle.input();
            writeln!(input, "late").unwrap();
            input.flush().unwrap();
        });
        assert_eq!(output(&mut client), (1, "echo late".into()));
    });
    client.handle.kill().unwrap();
    wait_until_removed(&record);
}

#[test]
fn a_wrong_token_gets_nothing() {
    let (client, record) = start("token");
    let saved = std::fs::read_to_string(&record).unwrap();
    let forged = record.with_file_name("forged.json");
    std::fs::write(&forged, saved.replace("secret", "guess")).unwrap();
    assert!(attach(&forged).is_err());
    client.handle.kill().unwrap();
    wait_until_removed(&record);
}
