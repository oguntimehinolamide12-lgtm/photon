use photon_agent::{AgentDriver, AgentEvent, PtyDriver};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

fn collect(rx: &Receiver<AgentEvent>, timeout: Duration) -> (String, i32) {
    let deadline = Instant::now() + timeout;
    let mut output = String::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("timed out waiting for PTY exit; output={:?}", output);
        }
        match rx.recv_timeout(remaining) {
            Ok(AgentEvent::Output(line)) => output.push_str(&line),
            Ok(AgentEvent::ErrorLine(_)) => {}
            Ok(AgentEvent::Exit(code)) => return (output, code),
            Err(e) => panic!("pty channel closed without exit: {}", e),
        }
    }
}

#[test]
fn pty_driver_runs_command_and_streams_output() {
    let driver = PtyDriver::new("fake-pty", "sh", vec!["-c".to_string(), "echo pty-works; sleep 0.2".to_string()]);
    let (pid, rx) = driver.start(PathBuf::from("/tmp").as_path(), "", &[]).unwrap();
    assert!(pid > 0);
    let (output, code) = collect(&rx, Duration::from_secs(10));
    assert_eq!(code, 0);
    assert!(output.contains("pty-works"), "output: {:?}", output);
}
