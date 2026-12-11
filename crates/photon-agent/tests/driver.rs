use photon_agent::{parse_opencode_line, spec_for, start, AgentEvent};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

fn fake_spec() -> photon_agent::AgentSpec {
    let mut spec = spec_for("fake").expect("fake spec exists");
    // Point at the workspace fixture regardless of the test's cwd.
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/fake_agent.py");
    spec.args = vec![script.to_string_lossy().into_owned(), "{prompt}".to_string()];
    spec
}

fn collect(rx: &Receiver<AgentEvent>, timeout: Duration) -> (Vec<String>, Vec<String>, i32) {
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut errors = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("timed out waiting for agent exit; output={:?} errors={:?}", output, errors);
        }
        match rx.recv_timeout(remaining) {
            Ok(AgentEvent::Output(line)) => output.push(line),
            Ok(AgentEvent::ErrorLine(line)) => errors.push(line),
            Ok(AgentEvent::Exit(code)) => return (output, errors, code),
            Err(_) => panic!("agent channel closed without exit"),
        }
    }
}

#[test]
fn fake_agent_echo_completes() {
    let spec = fake_spec();
    let (pid, rx) = start(&spec, PathBuf::from("/tmp").as_path(), "hello photon", &[]).unwrap();
    assert!(pid > 0);
    let (output, errors, code) = collect(&rx, Duration::from_secs(10));
    assert_eq!(code, 0);
    assert!(errors.is_empty());
    let joined = output.join("\n");
    assert!(joined.contains("received: hello photon"), "output: {}", joined);
    assert!(joined.contains("done: hello photon"), "output: {}", joined);
}

#[test]
fn fake_agent_error_exit_code_propagates() {
    let spec = fake_spec();
    let envs = vec![("FAKE_AGENT_MODE".to_string(), "error".to_string())];
    let (_, rx) = start(&spec, PathBuf::from("/tmp").as_path(), "boom", &envs).unwrap();
    let (_output, errors, code) = collect(&rx, Duration::from_secs(10));
    assert_eq!(code, 3);
    assert!(errors.iter().any(|e| e.contains("exploded")), "errors: {:?}", errors);
}

#[test]
fn fake_agent_blocked_can_be_killed() {
    let spec = fake_spec();
    let envs = vec![("FAKE_AGENT_MODE".to_string(), "blocked".to_string())];
    let (pid, rx) = start(&spec, PathBuf::from("/tmp").as_path(), "wait here", &envs).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    photon_agent::kill_process_group(pid);
    let (_output, _errors, code) = collect(&rx, Duration::from_secs(10));
    assert_ne!(code, 0, "killed agent must not exit 0");
}

#[test]
fn opencode_json_parser_extracts_text_only() {
    let text_line = r#"{"type":"text","timestamp":1,"sessionID":"ses_x","part":{"id":"prt_1","sessionID":"ses_x","messageID":"msg_1","type":"text","text":"pong.","time":{"start":1,"end":2}}}"#;
    assert_eq!(parse_opencode_line(text_line), Some("pong.".to_string()));

    let step_line = r#"{"type":"step_start","timestamp":1,"sessionID":"ses_x","part":{"id":"prt_2","type":"step-start"}}"#;
    assert_eq!(parse_opencode_line(step_line), None);

    assert_eq!(parse_opencode_line("not json"), None);
}

#[test]
fn real_specs_cover_the_fleet() {
    for id in ["opencode", "copilot", "claude", "codex", "fake"] {
        assert!(spec_for(id).is_some(), "missing spec for {}", id);
    }
    let opencode = spec_for("opencode").unwrap();
    assert!(opencode.args.iter().any(|a| a == "--format"));
}
