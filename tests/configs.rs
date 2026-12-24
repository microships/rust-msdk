use rust_msdk::configs::{self, Reference, Zone};
use std::{env, fs, path::Path, process::Command};
use tempfile::TempDir;

fn write(root: &Path, file: &str, data: &str) {
    let path = root.join(".mship").join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}
fn fixture() -> TempDir {
    let temp = tempfile::tempdir().unwrap();
    for file in [
        "mship.toml",
        "config/entry/ports.toml",
        "config/exit/ports.toml",
        "config/entry/adapters.toml",
        "config/exit/adapters.toml",
    ] {
        write(
            temp.path(),
            file,
            &fs::read_to_string(format!("examples/users/.mship/{file}")).unwrap(),
        );
    }
    for env in ["local", "stage", "production"] {
        for file in [
            format!("variables/{env}.env"),
            format!("config/entry/plugs/{env}.toml"),
            format!("config/exit/plugs/{env}.toml"),
        ] {
            write(
                temp.path(),
                &file,
                &fs::read_to_string(format!("examples/users/.mship/{file}")).unwrap(),
            );
        }
    }
    temp
}

#[test]
fn snapshot() {
    let temp = fixture();
    let app = configs::load(temp.path(), "local").unwrap();
    assert_eq!(app.variable("PAGE_SIZE"), Some("20"));
    assert_eq!(app.entry.get("readUser").unwrap().zone, Zone::Entry);
    assert!(app.entry.get("userStore").is_none());
    write(temp.path(), "config/exit/plugs/local.toml", "");
    assert!(configs::load(temp.path(), "local").is_err());
    std::thread::scope(|s| {
        for _ in 0..32 {
            s.spawn(|| {
                let port = app.exit.get("userStore").unwrap();
                assert_eq!(port.adapter.name, "sqlite");
                assert_eq!(port.adapter.params.text("path"), Some("users.db"));
            });
        }
    });
}

fn allow(r: &Reference) -> bool {
    r.name == "users"
        && r.version == "1.0.0"
        && r.env == "production"
        && r.zone == Zone::Exit
        && r.port == "userStore"
        && r.adapter == "mysql"
        && matches!(
            (r.param.as_str(), r.variable.as_str(), r.secret),
            ("host", "USERS_HOST", false) | ("password", "USERS_PASSWORD", true)
        )
}

// The child process isolates test inputs without unsafe process-wide mutation.
#[test]
fn policy() {
    if let Ok(case) = env::var("MSDK_INPUT_TEST_CASE") {
        let stage = configs::load_ports(Zone::Exit, "").unwrap();
        assert_eq!(stage.get("userStore").unwrap().adapter.name, "memory");
        assert!(configs::load(".", "production").is_err());
        let result = configs::load_with_policy(".", "production", allow);
        if case == "empty" || case == "missing_host" {
            assert!(result.is_err());
            return;
        }
        let app = result.unwrap();
        let port = app.exit.get("userStore").unwrap();
        let p = &port.adapter.params;
        assert_eq!(p.text("host"), Some("$UNCHANGED"));
        assert_eq!(
            p.text("password"),
            Some(if case == "file" {
                "fake-file-only"
            } else {
                "fake-process-only"
            })
        );
        assert_eq!(p.integer("port"), Some(3306));
        assert_eq!(p.float("timeout"), Some(2.5));
        assert_eq!(p.boolean("tls"), Some(true));
        assert_eq!(p.text("port"), None);
        assert!(!format!("{port:?}").contains("fake-"));
        return;
    }
    let temp = fixture();
    write(
        temp.path(),
        "secrets/production.env",
        "USERS_PASSWORD=fake-file-only",
    );
    write(
        temp.path(),
        "variables/production.env",
        "USERS_HOST=wrong-source",
    );
    for case in ["empty", "file", "process", "missing_host"] {
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.args(["--exact", "policy"])
            .current_dir(temp.path())
            .env_clear()
            .env("MSDK_INPUT_TEST_CASE", case)
            .env("MSA_ENV", "stage");
        if case != "missing_host" {
            cmd.env("USERS_HOST", "$UNCHANGED");
        }
        if case != "file" {
            cmd.env(
                "USERS_PASSWORD",
                if case == "empty" {
                    ""
                } else {
                    "fake-process-only"
                },
            );
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn escaped_dollar_and_shared_key() {
    let temp = fixture();
    write(
        temp.path(),
        "config/exit/ports.toml",
        "[readUser]\ncontract='UserStore'\noperations=['read']",
    );
    write(
        temp.path(),
        "config/exit/plugs/local.toml",
        "[readUser]\nadapter='sqlite'\npath='$$price'",
    );
    let app = configs::load(temp.path(), "local").unwrap();
    let exit = app.exit.get("readUser").unwrap();
    assert_eq!(exit.adapter.params.text("path"), Some("$price"));
    assert_ne!(exit.contract, app.entry.get("readUser").unwrap().contract);
}

#[test]
fn invalid_configs_fail_without_values() {
    let plug = "config/exit/plugs/local.toml";
    for (file, data) in [
        (plug, "[userStore]\nadapter='sqlite'\npath=1"),
        (plug, "[userStore]\nadapter='sqlite'\npath='$BAD-x'"),
        (plug, "[userStore]\nadapter='sqlite'\npath='ok'\nextra=true"),
        (
            plug,
            "[userStore]\nadapter='sqlite'\npath='x'\npath='fake-sensitive'",
        ),
        (plug, "[userStore]\nadapter='sqlite'\npath='x'\n[unknown]"),
        (plug, "[userStore]\nadapter='httpServer'"),
        (
            "config/entry/ports.toml",
            "[readUser]\ncontract='ReadUser'\ntransport='grpc'",
        ),
        (
            "config/exit/ports.toml",
            "[userStore]\ncontract='UserStore'\noperations=['read','read']",
        ),
        (
            "config/exit/adapters.toml",
            "[sqlite]\nimplements=['Other']",
        ),
        ("variables/local.env", "MSA_ENV=stage"),
        ("variables/local.env", "A=x\nA=fake-sensitive"),
        ("mship.toml", "name='x'\nversion='1'\nmsa='0.3.0'\nformat=2"),
        ("configs/ports.toml", ""),
        (
            plug,
            "[userStore]\nadapter='mysql'\nhost='x'\nport=1\ntls=true\ntimeout=1.0\npassword='fake-sensitive'",
        ),
    ] {
        let temp = fixture();
        write(temp.path(), file, data);
        let result = configs::load_with_policy(temp.path(), "local", |_| true);
        let Err(err) = result else {
            panic!("unexpected success for {file}")
        };
        assert!(!err.to_string().contains("fake-sensitive"));
    }
    assert!(configs::load("examples/users", "prod").is_err());
}

#[test]
fn empty_zone() {
    let temp = fixture();
    for file in ["ports.toml", "adapters.toml", "plugs/stage.toml"] {
        write(temp.path(), &format!("config/exit/{file}"), "")
    }
    let app = configs::load(temp.path(), "stage").unwrap();
    assert!(app.exit.is_empty());
    assert_eq!(app.entry.len(), 1);
}

#[test]
fn reject_public_and_private_use_of_one_reference() {
    let temp = fixture();
    write(
        temp.path(),
        "config/exit/plugs/production.toml",
        "[userStore]\nadapter='mysql'\nhost='$MSDK_DUAL'\nport=1\ntls=true\ntimeout=1.0\npassword='$MSDK_DUAL'",
    );
    let err = configs::load_with_policy(temp.path(), "production", |_| true)
        .err()
        .unwrap();
    assert!(err.to_string().contains("mixed public"));
}
