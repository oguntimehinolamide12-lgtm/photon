use photon_agent::{AcpDriver, AgentDriver, AgentEvent};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

fn collect(rx: &Receiver<AgentEvent>, timeout: Duration) -> (Vec<String>, Vec<String>, i32) {
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut errors = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!(
                "timed out waiting for ACP exit; output={:?} errors={:?}",
                output, errors
            );
        }
        match rx.recv_timeout(remaining) {
            Ok(AgentEvent::Output(line)) => output.push(line),
            Ok(AgentEvent::ErrorLine(line)) => errors.push(line),
            Ok(AgentEvent::Exit(code)) => return (output, errors, code),
            Err(e) => panic!("agent channel closed without exit: {}", e),
        }
    }
}

#[test]
fn acp_handshake_and_prompt_streaming() {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/fake_acp_agent.py");
    let driver = AcpDriver::new("python3", vec![script.to_string_lossy().into_owned()]);
    assert_eq!(driver.spec().provider_id, "acp");

    let (_pid, rx) = driver
        .start(PathBuf::from("/tmp").as_path(), "hello acp", &[])
        .unwrap();
    let (output, errors, code) = collect(&rx, Duration::from_secs(10));
    assert_eq!(code, 0, "errors: {:?}", errors);
    let joined = output.join("");
    assert!(joined.contains("hello from fake acp"), "joined: {}", joined);
    assert!(joined.contains("echo: hello acp"), "joined: {}", joined);
}
