use std::time::Duration;

use super::*;

async fn bridge(dir: &tempfile::TempDir) -> RunningBridge {
    run(BridgeConfig::user_unix_for_tests(dir.path()))
        .await
        .expect("run failed")
}

#[tokio::test]
async fn a_running_bridge_reports_no_ended_server() {
    let dir = tempfile::tempdir().unwrap();
    let mut bridge = bridge(&dir).await;
    let ended = tokio::time::timeout(Duration::from_millis(300), bridge.server_ended()).await;
    assert!(ended.is_err());
    bridge.shutdown();
}

#[tokio::test]
async fn either_server_ending_is_reported() {
    for expected in ["GUI", "daemon"] {
        let dir = tempfile::tempdir().unwrap();
        let mut bridge = bridge(&dir).await;
        match expected {
            "GUI" => bridge.servers.gui.abort(),
            _ => bridge.servers.daemon.abort(),
        }
        let ended = tokio::time::timeout(Duration::from_secs(5), bridge.server_ended()).await;
        assert_eq!(ended, Ok(expected));
        assert_eq!(bridge.server_ended().await, expected, "asked again");
        bridge.shutdown();
    }
}
