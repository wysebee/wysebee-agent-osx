//! The Android and iPhone toolkits: adb (`android_dev`) and xcrun (`ios_dev`) — each only
//! while the person has turned on its switch, off by default and forgotten on unpairing. adb
//! and xcrun here are `sh` scripts on the test PATH.

mod common;

use std::time::Duration;

use agent_core::agent::{ANDROID_OFF, IOS_OFF, PAUSED};
use common::{call, fake, pair, Bench};
use serde_json::{json, Value};

#[tokio::test]
async fn the_android_toolkit_runs_adb_only_while_its_switch_is_on() {
    let (fake, bench) = (fake().await, Bench::new());
    let agent = bench.agent(&fake);
    pair(&agent, &fake).await;
    let devices = json!({"tool": "android_devices"});
    assert_eq!(call(&agent, &fake, "c1", "android_dev", devices.clone()).await, json!({"ok": false, "error": ANDROID_OFF}));
    agent.set_android_dev(true);
    assert!(agent.status().android_dev);
    // No adb on this Mac: how to get it.
    let none = call(&agent, &fake, "c2", "android_dev", devices.clone()).await;
    assert_eq!(none["error"], agent_core::android::NO_ADB);
    // adb (the stand-in): the phones it lists.
    bench.script("adb", "printf 'List of devices attached\\nR58M\\tdevice model:Pixel_8\\n'");
    let listed = call(&agent, &fake, "c3", "android_dev", json!({"tool": "android_devices", "args": {}})).await;
    let phones: Value = serde_json::from_str(listed["result"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(phones, json!([{"serial": "R58M", "state": "device", "model": "Pixel 8"}]));
    // Paused: refused, the switch on or not.
    agent.set_paused(true).await;
    assert_eq!(call(&agent, &fake, "p1", "android_dev", devices.clone()).await, json!({"ok": false, "error": PAUSED}));
    agent.set_paused(false).await;
    // An adb that cannot be started.
    let adb = bench.bin().join("adb");
    std::fs::remove_file(&adb).unwrap();
    common::script(&bench.bin(), "adb", "");
    std::fs::write(&adb, [0xfe, 0xed, 0xfa, 0xce, 0, 0]).unwrap();
    let broken = call(&agent, &fake, "c4", "android_dev", devices).await;
    assert!(broken["error"].as_str().unwrap().starts_with("adb could not be run"), "{broken}");
    // Unpaired: forgotten.
    agent.unpair().await;
    assert!(!agent.state().android_dev);
}

#[tokio::test]
async fn the_iphone_toolkit_runs_xcrun_only_while_its_switch_is_on() {
    let (fake, bench) = (fake().await, Bench::new());
    let agent = bench.agent(&fake);
    pair(&agent, &fake).await;
    let devices = json!({"tool": "ios_devices"});
    assert_eq!(call(&agent, &fake, "c1", "ios_dev", devices.clone()).await, json!({"ok": false, "error": IOS_OFF}));
    agent.set_ios_dev(true);
    assert!(agent.status().ios_dev);
    // No xcrun on this Mac: how to get it.
    let none = call(&agent, &fake, "c2", "ios_dev", devices.clone()).await;
    assert_eq!(none["error"], agent_core::ios::NO_XCRUN);
    // xcrun (a script): its simulators; devicectl, which writes no answer here, adds no iPhone.
    bench.script("xcrun", r#"case "$1 $2" in "simctl list") echo '{"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-18-1": [{"udid": "S1", "name": "iPhone 16", "state": "Booted"}]}}';; *) exit 0;; esac"#);
    let listed = call(&agent, &fake, "c3", "ios_dev", json!({"tool": "ios_devices", "args": {}})).await;
    let rows: Value = serde_json::from_str(listed["result"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rows, json!([{"udid": "S1", "name": "iPhone 16", "os": "iOS 18.1", "kind": "simulator", "state": "Booted"}]));
    // An xcrun that runs too long is stopped; one that cannot be started is said so.
    bench.script("xcrun", "exec sleep 60");
    let slow = agent_core::ios::spawn(bench.bin().join("xcrun"), vec![], Duration::from_millis(300)).await;
    assert_eq!(slow.err().unwrap(), "xcrun took too long and was stopped.");
    let xcrun = bench.bin().join("xcrun");
    std::fs::remove_file(&xcrun).unwrap();
    common::script(&bench.bin(), "xcrun", "");
    std::fs::write(&xcrun, [0xfe, 0xed, 0xfa, 0xce, 0, 0]).unwrap();
    let broken = call(&agent, &fake, "c4", "ios_dev", devices).await;
    assert!(broken["error"].as_str().unwrap().starts_with("xcrun could not be run"), "{broken}");
    // Unpaired: forgotten.
    agent.unpair().await;
    assert!(!agent.state().ios_dev);
}
