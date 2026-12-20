#[cfg(unix)]
mod unix_gui_self_spawn_tests {
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before UNIX_EPOCH")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "portly_gui_spawn_test_{label}_{}_{}",
                std::process::id(),
                unique
            ));
            fs::create_dir_all(&path).expect("failed to create temp test dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn wait_for_file(path: &Path) -> String {
        for _ in 0..40 {
            if let Ok(content) = fs::read_to_string(path) {
                if !content.trim().is_empty() {
                    return content;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for marker file {}", path.display());
    }

    fn copy_standalone_cli(dest_dir: &Path) -> PathBuf {
        fs::create_dir_all(dest_dir).expect("create standalone dir");
        let dst = dest_dir.join("portly-cli");
        fs::copy(env!("CARGO_BIN_EXE_portly-cli"), &dst).expect("copy portly-cli binary");
        fs::set_permissions(&dst, fs::Permissions::from_mode(0o755)).expect("chmod portly-cli");
        dst
    }

    #[test]
    fn test_portly_gui_does_not_self_spawn_through_symlink_or_hardlink_on_path() {
        let tmp = TempDirGuard::new("no_loop");
        let standalone_cli = copy_standalone_cli(&tmp.path().join("standalone"));

        // Case 1: direct symlink `portly -> standalone/portly-cli`
        let bin_direct = tmp.path().join("bin_direct");
        fs::create_dir_all(&bin_direct).unwrap();
        let direct_link = bin_direct.join("portly");
        symlink(&standalone_cli, &direct_link).unwrap();

        let start = Instant::now();
        let out = Command::new(&direct_link)
            .arg("gui")
            .env("PATH", &bin_direct)
            .env_remove("PORTLY_GUI_SPAWNED")
            .output()
            .expect("run portly gui via direct symlink");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "portly gui should exit promptly without looping"
        );
        assert_eq!(out.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("was not found"),
            "expected not-found notice, got stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        // Case 2: chained symlink `portly -> link1 -> standalone/portly-cli`
        let bin_chained = tmp.path().join("bin_chained");
        fs::create_dir_all(&bin_chained).unwrap();
        let hop1 = tmp.path().join("hop1");
        symlink(&standalone_cli, &hop1).unwrap();
        let chained_link = bin_chained.join("portly");
        symlink(&hop1, &chained_link).unwrap();

        let out_chained = Command::new(&chained_link)
            .arg("gui")
            .env("PATH", &bin_chained)
            .env_remove("PORTLY_GUI_SPAWNED")
            .output()
            .expect("run portly gui via chained symlink");
        assert_eq!(out_chained.status.code(), Some(1));

        // Case 3: hardlink `portly` pointing to same inode as `standalone/portly-cli`
        let bin_hard = tmp.path().join("bin_hard");
        fs::create_dir_all(&bin_hard).unwrap();
        let hard_link = bin_hard.join("portly");
        fs::hard_link(&standalone_cli, &hard_link).unwrap();

        let out_hard = Command::new(&hard_link)
            .arg("gui")
            .env("PATH", &bin_hard)
            .env_remove("PORTLY_GUI_SPAWNED")
            .output()
            .expect("run portly gui via hardlink");
        assert_eq!(out_hard.status.code(), Some(1));
    }

    #[test]
    fn test_portly_gui_skips_self_symlink_and_launches_distinct_gui_on_path_or_sibling() {
        let tmp = TempDirGuard::new("distinct_gui");
        let standalone_cli = copy_standalone_cli(&tmp.path().join("standalone"));

        // Put self-symlink FIRST on PATH and a distinct GUI stub SECOND on PATH.
        let bin_first = tmp.path().join("bin_first");
        let bin_second = tmp.path().join("bin_second");
        fs::create_dir_all(&bin_first).unwrap();
        fs::create_dir_all(&bin_second).unwrap();

        let self_link = bin_first.join("portly");
        symlink(&standalone_cli, &self_link).unwrap();

        let gui_marker = tmp.path().join("gui_launched.log");
        let distinct_gui = bin_second.join("portly");
        fs::write(
            &distinct_gui,
            format!(
                "#!/bin/sh\necho \"args=$* guard=$PORTLY_GUI_SPAWNED\" > '{}'\n",
                gui_marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&distinct_gui, fs::Permissions::from_mode(0o755)).unwrap();

        let combined_path = format!("{}:{}", bin_first.display(), bin_second.display());
        let out = Command::new(&self_link)
            .arg("gui")
            .env("PATH", &combined_path)
            .env_remove("PORTLY_GUI_SPAWNED")
            .output()
            .expect("run portly gui with distinct GUI later on PATH");
        assert!(
            out.status.success(),
            "expected success launching distinct GUI: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let logged = wait_for_file(&gui_marker);
        assert!(
            logged.contains("args=gui") && logged.contains("guard=1"),
            "unexpected GUI launch marker: {logged}"
        );

        // Recursion guard: when PORTLY_GUI_SPAWNED=1 is already set, refuse to spawn again.
        let _ = fs::remove_file(&gui_marker);
        let guarded_out = Command::new(&self_link)
            .arg("gui")
            .env("PATH", &combined_path)
            .env("PORTLY_GUI_SPAWNED", "1")
            .output()
            .expect("run portly gui with recursion guard set");
        assert_eq!(guarded_out.status.code(), Some(1));
        assert!(
            !gui_marker.exists(),
            "GUI must not be spawned when PORTLY_GUI_SPAWNED is already set"
        );

        // Sibling GUI binary next to portly-cli must also launch cleanly.
        let sibling_dir = tmp.path().join("with_sibling");
        let sibling_cli = copy_standalone_cli(&sibling_dir);
        let sibling_marker = tmp.path().join("sibling_gui.log");
        let sibling_gui = sibling_dir.join("portly");
        fs::write(
            &sibling_gui,
            format!(
                "#!/bin/sh\necho \"sibling guard=$PORTLY_GUI_SPAWNED\" > '{}'\n",
                sibling_marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&sibling_gui, fs::Permissions::from_mode(0o755)).unwrap();

        let sibling_out = Command::new(&sibling_cli)
            .arg("gui")
            .env("PATH", "")
            .env_remove("PORTLY_GUI_SPAWNED")
            .output()
            .expect("run portly-cli gui with sibling GUI");
        assert!(sibling_out.status.success());
        let sib_logged = wait_for_file(&sibling_marker);
        assert!(sib_logged.contains("sibling guard=1"), "got: {sib_logged}");
    }
}
