//! The probe refuses Second Life before any traffic: run as a process, it stops on the login
//! address alone, before it reads the password file (which does not exist here).

use std::process::Command;

#[test]
fn the_probe_refuses_second_life_before_anything_else() {
    for (uri, scenarios) in [
        ("https://login.agni.lindenlab.com/cgi-bin/login.cgi", "all"),
        (
            "https://login.aditi.lindenlab.com/cgi-bin/login.cgi",
            "kick",
        ),
        ("https://lindenlab.com.evil.example/", "restart"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_ferro-probe"))
            .args([
                "--login-uri",
                uri,
                "--user",
                "Test Bot",
                "--password-file",
                "/nonexistent/ferro-probe-guard-test",
                "--remote-admin-password-file",
                "/nonexistent/ferro-probe-guard-test",
                "--scenarios",
                scenarios,
            ])
            .output()
            .expect("the probe runs");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{uri}: {err}");
        assert!(err.starts_with("refused:"), "{uri}: {err}");
        assert!(!err.contains("password-file"), "{uri}: {err}");
    }
}
