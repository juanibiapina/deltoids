//! The shell's settings from the shared `config.toml`: custom key
//! commands and the `[tui]` section (`quit_on_esc`, `vcs`, which picks Git
//! or GitButler mode, and `refresh_interval`, the seconds between checks for
//! changes). A `deltoids.tui.<key>` key in the local git
//! config of a repository sets a `[tui]` key for that repository only.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde::de;

use super::command::{self, CustomCommand, RawCommand};
use super::vcs::Backend;

/// The settings the shell reads at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ShellConfig {
    pub(super) commands: Vec<CustomCommand>,
    /// Whether `Esc` quits once there is nothing left to back out of.
    pub(super) quit_on_esc: bool,
    /// Git or GitButler mode: `deltoids.tui.vcs` in the local git config of
    /// the repository, else `vcs` under `[tui]`.
    pub(super) backend: Backend,
    /// How often the TUI checks the repository for changes. `None` turns
    /// the timer off.
    pub(super) refresh_interval: Option<Duration>,
}

/// Settings from `config.toml` and the local git config of the repository
/// enclosing `dir`. A missing or unreadable file, a parse error, or no
/// repository yields the defaults or the part that loaded (silent
/// fallback, matching the theme-loading policy).
pub(super) fn load(dir: &Path) -> ShellConfig {
    let text = deltoids::config::config_file_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let repo_keys = deltoids::git::Repo::discover_at(dir)
        .map(|repo| repo.local_config_section("deltoids", "tui"))
        .unwrap_or_default();
    parse(&text, &repo_keys)
}

/// `config_toml` with `repo_keys` (the `deltoids.tui` section of a
/// repository's local git config, as `(name, value)` pairs) laid over
/// `[tui]`.
///
/// Invalid TOML reads as an empty file. An invalid value under `[tui]` or
/// `[[commands]]` yields the defaults. Commands whose `key` is not exactly
/// one character are dropped.
pub(super) fn parse(config_toml: &str, repo_keys: &[(String, String)]) -> ShellConfig {
    let mut table: toml::Table = config_toml.parse().unwrap_or_default();
    overlay_repo_keys(&mut table, repo_keys);
    let config = CliConfig::deserialize(table).unwrap_or_default();
    ShellConfig {
        commands: command::custom_commands(config.commands),
        quit_on_esc: config.tui.quit_on_esc,
        backend: config.tui.vcs,
        refresh_interval: config.tui.refresh_interval,
    }
}

/// The CLI's view of `config.toml`: the `[[commands]]` array and the
/// `[tui]` section. Other sections (`[theme]`, `[lsp.<name>]`) are
/// ignored by serde, so this parses the same file the library reads for
/// the theme.
#[derive(Debug, Default, Deserialize)]
struct CliConfig {
    #[serde(default)]
    commands: Vec<RawCommand>,
    #[serde(default)]
    tui: TuiConfig,
}

/// The `[tui]` section.
#[derive(Debug, Deserialize)]
#[serde(default)]
struct TuiConfig {
    quit_on_esc: bool,
    vcs: Backend,
    #[serde(deserialize_with = "refresh_interval")]
    refresh_interval: Option<Duration>,
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            quit_on_esc: true,
            vcs: Backend::Git,
            refresh_interval: None,
        }
    }
}

/// The shortest refresh interval. The loop wakes every 250 ms
/// (`POLL_TIMEOUT`), so a timer cannot tick sooner.
const MIN_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

/// Read `refresh_interval` as seconds, no shorter than
/// [`MIN_REFRESH_INTERVAL`]. An invalid value turns the timer off, with no
/// error, because a type error would drop the rest of `[tui]`.
fn refresh_interval<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Duration>, D::Error> {
    let interval = match toml::Value::deserialize(deserializer)? {
        toml::Value::Integer(secs) if secs > 0 => Some(Duration::from_secs(secs as u64)),
        toml::Value::Float(secs) if secs > 0.0 => Duration::try_from_secs_f64(secs).ok(),
        _ => None,
    };
    Ok(interval.map(|interval| interval.max(MIN_REFRESH_INTERVAL)))
}

/// Lay the `[tui]` keys that `repo_keys` set over the `tui` table of
/// `config`. A `tui` that is not a table is left alone.
fn overlay_repo_keys(config: &mut toml::Table, repo_keys: &[(String, String)]) {
    let overlay = repo_tui_table(repo_keys);
    if overlay.is_empty() {
        return;
    }
    if let toml::Value::Table(tui) = config
        .entry("tui")
        .or_insert_with(|| toml::Table::new().into())
    {
        tui.extend(overlay);
    }
}

/// The `[tui]` keys that `repo_keys` set, each as the TOML value it
/// spells, or as a plain string when its key does not take that value. A
/// name with no `[tui]` key, or a value that its key takes in neither
/// form, is left out.
fn repo_tui_table(repo_keys: &[(String, String)]) -> toml::Table {
    let mut table = toml::Table::new();
    for (name, value) in repo_keys {
        let Some(key) = tui_keys().iter().find(|key| same_key(key, name)) else {
            continue;
        };
        let candidates = [toml_value(value), toml::Value::String(value.clone())];
        if let Some(value) = candidates.into_iter().find(|value| fits(key, value)) {
            table.insert(key.to_string(), value);
        }
    }
    table
}

/// The keys of `[tui]`: the fields of [`TuiConfig`], as serde names them.
fn tui_keys() -> &'static [&'static str] {
    let mut keys: &'static [&'static str] = &[];
    let _ = TuiConfig::deserialize(FieldNames(&mut keys));
    keys
}

/// Whether `[tui]` reads `value` under `key`, with no other key set.
fn fits(key: &str, value: &toml::Value) -> bool {
    let alone = toml::Table::from_iter([(key.to_string(), value.clone())]);
    TuiConfig::deserialize(alone).is_ok()
}

/// Whether the git config name `name` spells the `[tui]` key `key`. Git
/// names ignore case and allow no `_`, so the match ignores both.
fn same_key(key: &str, name: &str) -> bool {
    let fold = |text: &str| -> String {
        text.chars()
            .filter(|c| *c != '_')
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    fold(key) == fold(name)
}

/// The git config value `value` as the TOML value it spells.
fn toml_value(value: &str) -> toml::Value {
    let spells = |words: [&str; 3]| words.iter().any(|word| word.eq_ignore_ascii_case(value));
    if spells(["true", "yes", "on"]) {
        true.into()
    } else if spells(["false", "no", "off"]) {
        false.into()
    } else if let Ok(integer) = value.parse::<i64>() {
        integer.into()
    } else if let Ok(float) = value.parse::<f64>() {
        float.into()
    } else {
        value.into()
    }
}

/// A deserializer that only records the field names of the struct that
/// asks for them, and then fails.
struct FieldNames<'a>(&'a mut &'static [&'static str]);

impl<'de> serde::Deserializer<'de> for FieldNames<'_> {
    type Error = de::value::Error;

    fn deserialize_any<V: de::Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom("only a struct has field names"))
    }

    fn deserialize_struct<V: de::Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Self::Error> {
        *self.0 = fields;
        Err(de::Error::custom("field names recorded"))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map enum identifier ignored_any
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_git::TestRepo;

    fn parse_toml(text: &str) -> ShellConfig {
        parse(text, &[])
    }

    fn parse_commands(text: &str) -> Vec<CustomCommand> {
        parse_toml(text).commands
    }

    /// The `(name, value)` pairs of a `deltoids.tui` git config section.
    fn repo_keys(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn reads_quit_on_esc() {
        assert!(!parse_toml("[tui]\nquit_on_esc = false").quit_on_esc);
        assert!(parse_toml("[tui]\nquit_on_esc = true").quit_on_esc);
    }

    #[test]
    fn quit_on_esc_defaults_to_true() {
        assert!(parse_toml("").quit_on_esc);
        assert!(parse_toml("[tui]").quit_on_esc);
        assert!(parse_toml("[theme]\nmode = \"dark\"").quit_on_esc);
        assert!(parse_toml("not = valid = toml").quit_on_esc);
    }

    #[test]
    fn reads_the_refresh_interval_in_seconds() {
        assert_eq!(
            parse_toml("[tui]\nrefresh_interval = 2").refresh_interval,
            Some(Duration::from_secs(2))
        );
    }

    #[test]
    fn reads_a_fractional_refresh_interval() {
        assert_eq!(
            parse_toml("[tui]\nrefresh_interval = 0.5").refresh_interval,
            Some(Duration::from_millis(500))
        );
    }

    #[test]
    fn raises_a_short_refresh_interval_to_a_quarter_second() {
        assert_eq!(
            parse_toml("[tui]\nrefresh_interval = 0.1").refresh_interval,
            Some(Duration::from_millis(250))
        );
    }

    #[test]
    fn an_invalid_refresh_interval_turns_the_timer_off_and_keeps_the_rest() {
        for value in [
            "0", "0.0", "-3", "-0.5", "nan", "inf", "1e30", "\"2\"", "true", "[1]",
        ] {
            let config = parse_toml(&format!(
                "[tui]\nvcs = \"gitbutler\"\nrefresh_interval = {value}"
            ));
            assert_eq!(config.refresh_interval, None, "{value}");
            assert_eq!(config.backend, Backend::GitButler, "{value}");
        }
    }

    #[test]
    fn the_refresh_interval_defaults_to_off() {
        assert_eq!(parse_toml("").refresh_interval, None);
        assert_eq!(parse_toml("[tui]").refresh_interval, None);
        assert_eq!(parse_toml("not = valid = toml").refresh_interval, None);
    }

    #[test]
    fn an_old_config_without_a_refresh_interval_parses_as_before() {
        let toml = r#"
            [tui]
            quit_on_esc = false
            vcs = "gitbutler"

            [[commands]]
            key = "e"
            command = "echo hi"
        "#;
        assert_eq!(
            parse_toml(toml),
            ShellConfig {
                commands: vec![CustomCommand {
                    key: 'e',
                    command: "echo hi".to_string(),
                    subprocess: false,
                    description: String::new(),
                }],
                quit_on_esc: false,
                backend: Backend::GitButler,
                refresh_interval: None,
            }
        );
    }

    #[test]
    fn a_repo_refresh_interval_reads_as_seconds() {
        let config = parse("", &repo_keys(&[("refreshInterval", "0.5")]));
        assert_eq!(config.refresh_interval, Some(Duration::from_millis(500)));
    }

    #[test]
    fn reads_the_vcs_mode() {
        assert_eq!(
            parse_toml("[tui]\nvcs = \"gitbutler\"").backend,
            Backend::GitButler
        );
        assert_eq!(parse_toml("[tui]\nvcs = \"git\"").backend, Backend::Git);
    }

    #[test]
    fn the_vcs_mode_defaults_to_git() {
        assert_eq!(parse_toml("").backend, Backend::Git);
        assert_eq!(parse_toml("[tui]").backend, Backend::Git);
        assert_eq!(parse_toml("not = valid = toml").backend, Backend::Git);
        assert_eq!(parse_toml("[tui]\nvcs = \"svn\"").backend, Backend::Git);
    }

    #[test]
    fn with_no_repo_keys_the_tui_value_counts() {
        let toml = "[tui]\nvcs = \"gitbutler\"\nquit_on_esc = false";
        let config = parse(toml, &[]);
        assert_eq!(config.backend, Backend::GitButler);
        assert!(!config.quit_on_esc);
    }

    #[test]
    fn a_repo_key_beats_the_same_key_under_tui() {
        let config = parse("[tui]\nvcs = \"git\"", &repo_keys(&[("vcs", "gitbutler")]));
        assert_eq!(config.backend, Backend::GitButler);
    }

    #[test]
    fn a_repo_key_counts_with_no_tui_section_and_with_invalid_toml() {
        for toml in ["", "not = valid = toml"] {
            let config = parse(toml, &repo_keys(&[("vcs", "gitbutler")]));
            assert_eq!(config.backend, Backend::GitButler, "{toml:?}");
        }
    }

    #[test]
    fn a_repo_key_name_matches_its_tui_key_with_case_and_underscores_ignored() {
        for name in ["quitOnEsc", "quitonesc", "QUITONESC", "quit_on_esc"] {
            let config = parse("[tui]\nquit_on_esc = true", &repo_keys(&[(name, "false")]));
            assert!(!config.quit_on_esc, "{name}");
        }
    }

    #[test]
    fn git_boolean_words_read_as_booleans() {
        for (word, quit) in [
            ("no", false),
            ("off", false),
            ("FALSE", false),
            ("yes", true),
            ("on", true),
            ("True", true),
        ] {
            let toml = format!("[tui]\nquit_on_esc = {}", !quit);
            let config = parse(&toml, &repo_keys(&[("quitOnEsc", word)]));
            assert_eq!(config.quit_on_esc, quit, "{word}");
        }
    }

    #[test]
    fn a_git_number_reads_as_a_number_that_no_tui_key_takes() {
        let toml = "[tui]\nquit_on_esc = false\nvcs = \"gitbutler\"";
        for (name, value) in [
            ("quitOnEsc", "1"),
            ("quitOnEsc", "0"),
            ("vcs", "2"),
            ("vcs", "0.5"),
        ] {
            let config = parse(toml, &repo_keys(&[(name, value)]));
            assert_eq!(config, parse_toml(toml), "{name} = {value}");
        }
    }

    #[test]
    fn a_repo_value_that_does_not_fit_keeps_the_tui_value_and_the_rest() {
        let toml = r#"
            [tui]
            quit_on_esc = false
            vcs = "gitbutler"

            [[commands]]
            key = "e"
            command = "echo hi"
        "#;
        let config = parse(toml, &repo_keys(&[("quitOnEsc", "maybe"), ("vcs", "git")]));
        assert_eq!(
            config,
            ShellConfig {
                backend: Backend::Git,
                ..parse_toml(toml)
            }
        );
    }

    #[test]
    fn a_repo_key_with_no_tui_key_changes_nothing() {
        let toml = "[tui]\nquit_on_esc = false";
        let config = parse(toml, &repo_keys(&[("quit", "true"), ("color", "red")]));
        assert_eq!(config, parse_toml(toml));
    }

    #[test]
    fn parse_commands_reads_a_command_block() {
        let toml = r#"
            [[commands]]
            key = "e"
            command = "dev tmux edit {{filename}}"
            description = "edit in a tmux pane"
        "#;
        let cmds = parse_commands(toml);
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].key, 'e');
        assert_eq!(cmds[0].command, "dev tmux edit {{filename}}");
        assert!(!cmds[0].subprocess);
        assert_eq!(cmds[0].description, "edit in a tmux pane");
    }

    #[test]
    fn parse_commands_reads_subprocess_flag() {
        let toml = r#"
            [[commands]]
            key = "E"
            command = "nvim {{filename}}"
            subprocess = true
        "#;
        let cmds = parse_commands(toml);
        assert_eq!(cmds.len(), 1);
        assert!(cmds[0].subprocess);
        // Absent description defaults to empty.
        assert_eq!(cmds[0].description, "");
    }

    #[test]
    fn parse_commands_defaults_subprocess_to_false() {
        let toml = r#"
            [[commands]]
            key = "e"
            command = "echo hi"
        "#;
        let cmds = parse_commands(toml);
        assert!(!cmds[0].subprocess);
    }

    #[test]
    fn parse_commands_ignores_theme_section() {
        let toml = r##"
            [theme]
            mode = "dark"

            [[commands]]
            key = "e"
            command = "echo hi"
        "##;
        let cmds = parse_commands(toml);
        assert_eq!(cmds.len(), 1);
    }

    #[test]
    fn parse_commands_empty_when_no_commands() {
        assert!(parse_commands("[theme]\nmode = \"dark\"").is_empty());
        assert!(parse_commands("").is_empty());
    }

    #[test]
    fn parse_commands_empty_on_bad_toml() {
        assert!(parse_commands("not = valid = toml").is_empty());
    }

    #[test]
    fn parse_commands_drops_multi_char_and_empty_keys() {
        let toml = r#"
            [[commands]]
            key = "ee"
            command = "echo hi"

            [[commands]]
            key = ""
            command = "echo hi"

            [[commands]]
            key = "e"
            command = "echo ok"
        "#;
        let cmds = parse_commands(toml);
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].command, "echo ok");
    }

    #[test]
    fn a_repo_key_counts_from_a_subdirectory_and_a_linked_worktree_and_a_global_key_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let repo = TestRepo::init(dir.path());
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        repo.stage_all();
        repo.commit("init");
        repo.git(&["config", "deltoids.tui.vcs", "gitbutler"]);
        let subdirectory = dir.path().join("nested");
        std::fs::create_dir(&subdirectory).unwrap();
        let linked = tempfile::tempdir().unwrap();
        let worktree = linked.path().join("linked");
        repo.git(&[
            "worktree",
            "add",
            "-q",
            worktree.to_str().unwrap(),
            "-b",
            "linked",
        ]);
        // Also the config home, with no `deltoids/config.toml` in it.
        let home = tempfile::tempdir().unwrap();
        let global = home.path().join("gitconfig");
        std::fs::write(&global, "[deltoids \"tui\"]\n\tquitOnEsc = false\n").unwrap();
        let module = module_path!().split_once("::").unwrap().1;

        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("{module}::load_under_a_global_git_config"),
                "--exact",
                "--ignored",
            ])
            .env_remove("GIT_DIR")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_CONFIG_GLOBAL", &global)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("XDG_CONFIG_HOME", home.path())
            .env("DELTOIDS_TEST_SUBDIRECTORY", &subdirectory)
            .env("DELTOIDS_TEST_WORKTREE", &worktree)
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&child.stdout);
        let stderr = String::from_utf8_lossy(&child.stderr);
        assert!(child.status.success(), "{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}");
    }

    /// Half of
    /// [`a_repo_key_counts_from_a_subdirectory_and_a_linked_worktree_and_a_global_key_does_not`],
    /// which runs it with git's global config set to a file that holds a
    /// key.
    #[test]
    #[ignore = "a_repo_key_counts_from_a_subdirectory_and_a_linked_worktree_and_a_global_key_does_not runs it"]
    fn load_under_a_global_git_config() {
        for var in ["DELTOIDS_TEST_SUBDIRECTORY", "DELTOIDS_TEST_WORKTREE"] {
            let path = std::env::var_os(var).unwrap();
            let config = load(Path::new(&path));
            assert_eq!(config.backend, Backend::GitButler, "{var}: local key");
            assert!(config.quit_on_esc, "{var}: global key leaked");
        }
    }
}
