// Unit tests for automatic `.env` / `.enginedge.conf` configuration loading.
//
// These exercise the pieces factored out of `load_local_config()` in `main.rs`.
// They are `include!`d from `main.rs` so they can reach crate-private items.

#[cfg(test)]
mod tests_support {
    use once_cell::sync::Lazy;
    use std::sync::Mutex;

    /// Serializes tests that mutate the process environment or the current working
    /// directory: cargo runs tests in parallel threads within a single process.
    pub static ENV_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

    /// Clears a variable on construction and removes it on drop so tests never
    /// leak environment state into one another.
    pub struct EnvGuard {
        key: String,
    }

    impl EnvGuard {
        pub fn new(key: &str) -> Self {
            std::env::remove_var(key);
            Self { key: key.to_string() }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            std::env::remove_var(&self.key);
        }
    }

    pub fn env_guard(key: &str) -> EnvGuard {
        EnvGuard::new(key)
    }
}

#[cfg(test)]
mod config_parsing_tests {
    use super::*;

    #[test]
    fn test_parse_skips_blank_and_comment_lines() {
        let content = "\n# a full-line comment\n   \n\t# indented comment\nFOO=bar\n";
        let pairs = parse_env_content(content);
        assert_eq!(pairs, vec![("FOO".to_string(), "bar".to_string())]);
    }

    #[test]
    fn test_parse_trims_key_and_value_whitespace() {
        let pairs = parse_env_content("   ENGINEDGE_MODE   =   eval   \n");
        assert_eq!(pairs, vec![("ENGINEDGE_MODE".to_string(), "eval".to_string())]);
    }

    #[test]
    fn test_parse_strips_matching_quotes_only() {
        let pairs = parse_env_content("A=\"quoted value\"\nB='single value'\nC=bare\n");
        assert_eq!(
            pairs,
            vec![
                ("A".to_string(), "quoted value".to_string()),
                ("B".to_string(), "single value".to_string()),
                ("C".to_string(), "bare".to_string()),
            ]
        );

        // Mismatched / degenerate quoting is preserved verbatim.
        let pairs = parse_env_content("D=\"mismatched'\nF=x\"y\"\n");
        assert_eq!(pairs[0].1, "\"mismatched'");
        assert_eq!(pairs[1].1, "x\"y\"");
    }

    #[test]
    fn test_parse_value_containing_equals_and_hash() {
        let pairs = parse_env_content(
            "ENGINEDGE_HUB_URL=wss://hub.example.com/path?token=abc==\nCACHE_TTL=30 # comment\n",
        );
        assert_eq!(
            pairs[0],
            (
                "ENGINEDGE_HUB_URL".to_string(),
                "wss://hub.example.com/path?token=abc==".to_string()
            )
        );
        // Inline comments remain part of the value (only full-line comments are stripped).
        assert_eq!(pairs[1], ("CACHE_TTL".to_string(), "30 # comment".to_string()));
    }

    #[test]
    fn test_parse_empty_value_and_malformed_lines() {
        let pairs = parse_env_content("EMPTY=\nNO_SEPARATOR\n=orphan_value\nGOOD=1\n");
        assert_eq!(
            pairs,
            vec![
                ("EMPTY".to_string(), String::new()),
                ("GOOD".to_string(), "1".to_string()),
            ]
        );
    }

    #[test]
    fn test_parse_handles_crlf_line_endings() {
        let pairs = parse_env_content("A=1\r\nB=2\r\n");
        assert_eq!(
            pairs,
            vec![
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "2".to_string()),
            ]
        );
    }

    #[test]
    fn test_parse_empty_content() {
        assert!(parse_env_content("").is_empty());
        assert!(parse_env_content("\n\n# only comments\n").is_empty());
    }
}

#[cfg(test)]
mod config_discovery_tests {
    use super::tests_support::{env_guard, ENV_LOCK};
    use super::*;

    #[test]
    fn test_shared_helpers_are_wired() {
        // Sanity check: the shared guard clears on construction and restores on drop.
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let key = "ENGINEDGE_TEST_SHARED_HELPER";
        {
            let _guard = env_guard(key);
            assert!(std::env::var(key).is_err());
            std::env::set_var(key, "1");
            assert_eq!(std::env::var(key).unwrap(), "1");
        }
        assert!(std::env::var(key).is_err(), "guard must clean up on drop");
    }

    #[test]
    fn test_discover_prefers_nearest_directory() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let nested = root.join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();

        // Nothing configured anywhere yet -> the upward walk finds nothing.
        assert_eq!(discover_config_file(&nested), None);

        // A parent-level config is discovered from a deeply nested directory.
        let parent_conf = root.join(".env");
        std::fs::write(&parent_conf, "FROM=parent\n").unwrap();
        assert_eq!(discover_config_file(&nested), Some(parent_conf));

        // A nearer config file short-circuits the walk.
        let nearest_conf = nested.join(".enginedge.conf");
        std::fs::write(&nearest_conf, "FROM=nearest\n").unwrap();
        assert_eq!(discover_config_file(&nested), Some(nearest_conf));
    }

    #[test]
    fn test_discover_prefers_env_over_conf_in_same_directory() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let conf = dir.join(".enginedge.conf");
        std::fs::write(&conf, "SRC=conf\n").unwrap();
        assert_eq!(discover_config_file(dir), Some(conf));

        let env_file = dir.join(".env");
        std::fs::write(&env_file, "SRC=env\n").unwrap();
        assert_eq!(discover_config_file(dir), Some(env_file));
    }

    #[test]
    fn test_discover_ignores_directories_named_like_config() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        // A *directory* named `.env` must not be treated as a config file.
        std::fs::create_dir(tmp.path().join(".env")).unwrap();
        assert_eq!(discover_config_file(tmp.path()), None);
    }

    #[test]
    fn test_apply_env_pairs_sets_process_environment() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let key = "ENGINEDGE_TEST_APPLY_PAIRS";
        let _guard = env_guard(key);
        assert!(std::env::var(key).is_err());

        apply_env_pairs(&[(key.to_string(), "wss://hub.example.com".to_string())]);
        assert_eq!(std::env::var(key).unwrap(), "wss://hub.example.com");

        // Sequential application is last-write-wins.
        apply_env_pairs(&[(key.to_string(), "override".to_string())]);
        assert_eq!(std::env::var(key).unwrap(), "override");
    }

    #[test]
    fn test_load_local_config_end_to_end_from_nested_cwd() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let nested = root.join("crate").join("sub");
        std::fs::create_dir_all(&nested).unwrap();

        let hub_key = "ENGINEDGE_TEST_E2E_HUB_URL";
        let mode_key = "ENGINEDGE_TEST_E2E_MODE";
        let quote_key = "ENGINEDGE_TEST_E2E_QUOTED";
        let ignored_key = "ENGINEDGE_TEST_E2E_COMMENTED";
        let _g1 = env_guard(hub_key);
        let _g2 = env_guard(mode_key);
        let _g3 = env_guard(quote_key);
        let _g4 = env_guard(ignored_key);

        std::fs::write(
            root.join(".enginedge.conf"),
            format!(
                "# EnginEdge local config\n{hub_key}=wss://hub.example.com/ws\n{mode_key}=eval\n{quote_key}=\"quoted value\"\n# {ignored_key}=should-not-load\n"
            ),
        )
        .unwrap();

        let original_cwd = std::env::current_dir().unwrap();
        std::env::set_current_dir(&nested).unwrap();

        // Run the production entry point from a deeply nested directory.
        let outcome = std::panic::catch_unwind(load_local_config);
        let restored = std::env::set_current_dir(&original_cwd);
        assert!(restored.is_ok(), "failed to restore original cwd");
        assert!(outcome.is_ok(), "load_local_config panicked");

        assert_eq!(std::env::var(hub_key).unwrap(), "wss://hub.example.com/ws");
        assert_eq!(std::env::var(mode_key).unwrap(), "eval");
        assert_eq!(std::env::var(quote_key).unwrap(), "quoted value");
        assert!(
            std::env::var(ignored_key).is_err(),
            "commented-out keys must not be loaded"
        );
    }

    #[test]
    fn test_load_local_config_no_config_is_a_noop() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let key = "ENGINEDGE_TEST_NOOP";
        let _guard = env_guard(key);

        let original_cwd = std::env::current_dir().unwrap();
        std::env::set_current_dir(tmp.path()).unwrap();
        let outcome = std::panic::catch_unwind(load_local_config);
        let restored = std::env::set_current_dir(&original_cwd);
        assert!(restored.is_ok(), "failed to restore original cwd");
        assert!(outcome.is_ok(), "load_local_config panicked without a config file");

        assert!(std::env::var(key).is_err());
    }
}
