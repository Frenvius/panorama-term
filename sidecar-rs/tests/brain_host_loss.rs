use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = ((1 + payload.len()) as u32).to_be_bytes().to_vec();
    out.push(kind);
    out.extend_from_slice(payload);
    out
}

// A brain left behind by a replaced host holds the brain port, so the new host never starts one it can reach.
#[test]
fn brain_exits_when_its_host_goes_away() {
    let home = std::env::temp_dir().join(format!("panorama-brain-host-loss-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let host = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut brain = Command::new(env!("CARGO_BIN_EXE_panorama-brain"))
        .arg("--daemon")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("PANORAMA_CONFIG_DIR", home.join(".panorama"))
        .env("PANORAMA_HOST_PORT", host.local_addr().unwrap().port().to_string())
        .env("PANORAMA_SIDECAR_PORT", free_port().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let (mut conn, _) = host.accept().unwrap();
    let mut header = [0u8; 5];
    conn.read_exact(&mut header).unwrap();
    let mut body = vec![0u8; u32::from_be_bytes(header[..4].try_into().unwrap()) as usize - 1];
    conn.read_exact(&mut body).unwrap();
    let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["op"], "list");
    let reply = serde_json::json!({ "id": request["id"], "sessions": [] }).to_string();
    conn.write_all(&frame(0x02, reply.as_bytes())).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    drop(conn);
    drop(host);

    let deadline = Instant::now() + Duration::from_secs(10);
    let exited = loop {
        if brain.try_wait().unwrap().is_some() {
            break true;
        }
        if Instant::now() > deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !exited {
        let _ = brain.kill();
        let _ = brain.wait();
    }
    let _ = std::fs::remove_dir_all(&home);
    assert!(exited, "brain still running 10s after its host went away");
}
