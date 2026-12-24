mod support;

use std::process::{Command, Output};

use support::tmp::{test_dir, TestDir};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cuemix-web"))
        .args(args)
        .env_remove("CUEMIX_CONFIG")
        .env_remove("CUEMIX_HTTP_BIND")
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn config(tag: &str, admin_token: &str) -> (TestDir, String) {
    let dir = test_dir("cli", tag);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("config.toml");
    std::fs::write(
        &file,
        format!(
            "[network]\nhttp_bind = \"127.0.0.1:8123\"\nmdns_hostname = \"studio\"\n[web]\nadmin_token = \"{admin_token}\"\n[storage]\nadmin_token_file = \"{}\"\n",
            dir.join("admin-token").display()
        ),
    )
    .unwrap();
    let path = file.display().to_string();
    (dir, path)
}

#[test]
fn version_and_help_print_and_exit_cleanly() {
    for flag in ["--version", "-V"] {
        let out = run(&[flag]);
        assert!(out.status.success(), "{flag}");
        assert_eq!(
            text(&out.stdout).trim(),
            format!("cuemix-web {}", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
    for flag in ["--help", "-h"] {
        let out = run(&[flag]);
        assert!(out.status.success(), "{flag}");
        assert!(text(&out.stdout).starts_with("Usage: cuemix-web"), "{flag}");
    }
}

#[test]
fn bad_arguments_are_refused_with_the_reason() {
    for (args, reason) in [
        (&["--nope"][..], "unknown argument"),
        (&["--config"][..], "--config requires a path"),
    ] {
        let out = run(args);
        assert!(!out.status.success(), "{args:?}");
        assert!(text(&out.stderr).contains(reason), "{args:?}");
    }
}

#[test]
fn the_pair_link_is_printed_from_the_saved_token() {
    let (dir, path) = config("link", "auto");
    let token = "5a".repeat(32);
    std::fs::write(dir.join("admin-token"), &token).unwrap();
    for flag in ["--config", "-c"] {
        let out = run(&[flag, &path, "--pair-link"]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(
            text(&out.stdout).lines().next(),
            Some(format!("http://studio.local:8123/#pair={token}").as_str()),
            "{flag}"
        );
    }
}

#[test]
fn no_pair_link_without_a_token() {
    for (admin_token, reason) in [
        ("", "the admin token is off"),
        ("auto", "does not exist yet"),
    ] {
        let (_dir, path) = config("none", admin_token);
        let out = run(&["--config", &path, "--pair-link"]);
        assert!(!out.status.success(), "{admin_token}");
        assert!(text(&out.stderr).contains(reason), "{}", text(&out.stderr));
    }
}
