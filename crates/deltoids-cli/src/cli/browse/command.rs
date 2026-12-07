//! The shell's settings from the shared `config.toml`: custom key
//! commands and the `[tui]` section (`quit_on_esc`, and `vcs`, which picks
//! Git or GitButler mode). A `deltoids.tui.<key>` key in the local git
//! config of a repository sets a `[tui]` key for that repository only.
//!
//! Custom key commands are user-configured keybindings that run a shell
//! command against the currently-selected file. They come from the
//! `[[commands]]` array. Each command binds a single `key` to a shell
//! `command` template. The template's `{{filename}}` token expands to the
//! shell-quoted absolute path of the selected file (see [`expand`]).
//!
//! Two run modes (chosen per command by the `subprocess` flag):
//! - background (default): the shell dispatches the command and keeps
//!   rendering, never touching the terminal (no flicker).
//! - subprocess (`subprocess = true`): the TUI suspends, hands the
//!   terminal to the child (an inline editor), then restores.
//!
//! This module owns loading, parsing, and placeholder expansion; the
//! run paths live in [`super::suspend`] and routing in [`super`].

use std::path::Path;

use serde::Deserialize;
use serde::de::{self, value::StrDeserializer};

use super::vcs::Backend;

/// One configured custom command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CustomCommand {
    /// The single key that triggers the command.
    pub(super) key: char,
    /// The shell command template (e.g. `"nvim {{filename}}"`).
    pub(super) command: String,
    /// `true` to suspend the TUI and run in the foreground; `false`
    /// (default) to dispatch in the background without touching the
    /// terminal.
    pub(super) subprocess: bool,
    /// Human description for the help popup.
    pub(super) description: String,
}

/// The settings the shell reads from `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ShellConfig {
    pub(super) commands: Vec<CustomCommand>,
    /// Whether `Esc` quits once there is nothing left to back out of.
    pub(super) quit_on_esc: bool,
    /// Git or GitButler mode, for each repository that does not set
    /// `deltoids.tui.vcs` in its own git config.
    pub(super) backend: Backend,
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
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            quit_on_esc: true,
            vcs: Backend::Git,
        }
    }
}

/// A raw `[[commands]]` table before narrowing `key` to a single char.
#[derive(Debug, Deserialize)]
struct RawCommand {
    key: String,
    command: String,
    #[serde(default)]
    subprocess: bool,
    #[serde(default)]
    description: Option<String>,
}

/// Load the shell's settings from the shared `config.toml`, and from the
/// local git config of the repository at the working directory.
///
/// A missing file, unreadable file, or parse error yields the defaults
/// (silent fallback, matching the theme-loading policy).
pub(super) fn load_config() -> ShellConfig {
    let text = deltoids::config::config_file_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    parse_config_at(&text, Path::new("."))
}

/// Parse a `config.toml` body into the shell's settings.
///
/// Pure and unit-testable. TOML parse failure yields the defaults.
/// Commands whose `key` is not exactly one character are dropped.
fn parse_config(text: &str) -> ShellConfig {
    let config = toml::from_str::<CliConfig>(text).unwrap_or_default();
    ShellConfig {
        commands: custom_commands(config.commands),
        quit_on_esc: config.tui.quit_on_esc,
        backend: config.tui.vcs,
    }
}

/// The git config key that sets the mode for one repository.
const REPO_VCS_KEY: &str = "deltoids.tui.vcs";

/// The mode for `repo`: `deltoids.tui.vcs` in the repository's own git
/// config, else `global`, the `vcs` setting under `[tui]`.
pub(super) fn repo_backend(repo: &deltoids::git::Repo, global: Backend) -> Backend {
    resolve_backend(global, repo.local_config_string(REPO_VCS_KEY).as_deref())
}

/// `repo_value` when it names a mode, as `vcs` does under `[tui]`, else
/// `global`.
fn resolve_backend(global: Backend, repo_value: Option<&str>) -> Backend {
    repo_value
        .and_then(|value| {
            Backend::deserialize(StrDeserializer::<de::value::Error>::new(value)).ok()
        })
        .unwrap_or(global)
}

/// [`parse_config`] for the repository that encloses `dir`, whose own git
/// config can set each `[tui]` key as `deltoids.tui.<key>`.
fn parse_config_at(text: &str, dir: &Path) -> ShellConfig {
    let repo_keys = deltoids::git::Repo::discover_at(dir)
        .map(|repo| repo.local_config_section("deltoids", "tui"))
        .unwrap_or_default();
    parse_config_for_repo(text, &repo_keys)
}

/// [`parse_config`] with the `repo_keys` of `deltoids.tui` laid over
/// `[tui]`.
fn parse_config_for_repo(text: &str, repo_keys: &[(String, String)]) -> ShellConfig {
    let overlay = repo_tui_table(repo_keys);
    if overlay.is_empty() {
        return parse_config(text);
    }
    let mut config: toml::Table = text.parse().unwrap_or_default();
    if let toml::Value::Table(tui) = config
        .entry("tui")
        .or_insert_with(|| toml::Table::new().into())
    {
        tui.extend(overlay);
    }
    parse_config(&config.to_string())
}

/// The `[tui]` keys that `repo_keys` set, each as the TOML value it
/// spells. A name with no `[tui]` key, or a value that its `[tui]` key
/// rejects, is left out.
fn repo_tui_table(repo_keys: &[(String, String)]) -> toml::Table {
    let mut table = toml::Table::new();
    for (name, value) in repo_keys {
        let Some(key) = tui_keys().iter().find(|key| same_key(key, name)) else {
            continue;
        };
        let value = toml_value(value);
        if fits(key, &value) {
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

/// Narrow raw `[[commands]]` tables to single-key custom commands.
fn custom_commands(raw: Vec<RawCommand>) -> Vec<CustomCommand> {
    raw.into_iter()
        .filter_map(|raw| {
            let mut chars = raw.key.chars();
            let key = chars.next()?;
            if chars.next().is_some() {
                // Multi-char key: drop in v1.
                return None;
            }
            Some(CustomCommand {
                key,
                command: raw.command,
                subprocess: raw.subprocess,
                description: raw.description.unwrap_or_default(),
            })
        })
        .collect()
}

/// Expand a command template against the selected `file`.
///
/// v1 recognises exactly one placeholder, `{{filename}}` (lazygit's
/// spelling), replaced with the shell-quoted absolute path so paths with
/// spaces survive `sh -c`. This is literal substitution, not a template
/// engine: other `{{...}}` tokens are left verbatim.
pub(super) fn expand(template: &str, file: &Path) -> String {
    template.replace("{{filename}}", &shell_quote(&file.to_string_lossy()))
}

/// Single-quote a string for a POSIX shell, escaping embedded quotes.
pub(super) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn parse_commands(text: &str) -> Vec<CustomCommand> {
        parse_config(text).commands
    }

    #[test]
    fn parse_config_reads_quit_on_esc() {
        assert!(!parse_config("[tui]\nquit_on_esc = false").quit_on_esc);
        assert!(parse_config("[tui]\nquit_on_esc = true").quit_on_esc);
    }

    #[test]
    fn parse_config_defaults_quit_on_esc_to_true() {
        assert!(parse_config("").quit_on_esc);
        assert!(parse_config("[tui]").quit_on_esc);
        assert!(parse_config("[theme]\nmode = \"dark\"").quit_on_esc);
        assert!(parse_config("not = valid = toml").quit_on_esc);
    }

    #[test]
    fn parse_config_reads_the_vcs_mode() {
        assert_eq!(
            parse_config("[tui]\nvcs = \"gitbutler\"").backend,
            Backend::GitButler
        );
        assert_eq!(parse_config("[tui]\nvcs = \"git\"").backend, Backend::Git);
    }

    #[test]
    fn parse_config_defaults_the_vcs_mode_to_git() {
        assert_eq!(parse_config("").backend, Backend::Git);
        assert_eq!(parse_config("[tui]").backend, Backend::Git);
        assert_eq!(parse_config("not = valid = toml").backend, Backend::Git);
        assert_eq!(parse_config("[tui]\nvcs = \"svn\"").backend, Backend::Git);
    }

    #[test]
    fn a_repo_vcs_value_beats_the_global_mode() {
        assert_eq!(
            resolve_backend(Backend::Git, Some("gitbutler")),
            Backend::GitButler
        );
        assert_eq!(
            resolve_backend(Backend::GitButler, Some("git")),
            Backend::Git
        );
    }

    #[test]
    fn an_invalid_repo_vcs_value_keeps_the_global_mode() {
        for value in ["svn", "GitButler", ""] {
            assert_eq!(
                resolve_backend(Backend::GitButler, Some(value)),
                Backend::GitButler,
                "{value:?}"
            );
            assert_eq!(
                resolve_backend(Backend::Git, Some(value)),
                Backend::Git,
                "{value:?}"
            );
        }
    }

    #[test]
    fn a_repo_key_beats_the_same_key_under_tui() {
        let config =
            parse_config_for_repo("[tui]\nvcs = \"git\"", &repo_keys(&[("vcs", "gitbutler")]));
        assert_eq!(config.backend, Backend::GitButler);
    }

    #[test]
    fn a_repo_key_name_matches_its_tui_key_with_case_and_underscores_ignored() {
        for name in ["quitOnEsc", "quitonesc", "QUITONESC", "quit_on_esc"] {
            let config =
                parse_config_for_repo("[tui]\nquit_on_esc = true", &repo_keys(&[(name, "false")]));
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
            let config = parse_config_for_repo(&toml, &repo_keys(&[("quitOnEsc", word)]));
            assert_eq!(config.quit_on_esc, quit, "{word}");
        }
    }

    #[test]
    fn a_git_number_reads_as_a_toml_number() {
        assert_eq!(toml_value("2"), toml::Value::Integer(2));
        assert_eq!(toml_value("-3"), toml::Value::Integer(-3));
        assert_eq!(toml_value("0.5"), toml::Value::Float(0.5));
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
        let config =
            parse_config_for_repo(toml, &repo_keys(&[("quitOnEsc", "maybe"), ("vcs", "git")]));
        assert_eq!(
            config,
            ShellConfig {
                backend: Backend::Git,
                ..parse_config(toml)
            }
        );
    }

    #[test]
    fn a_key_in_the_local_git_config_of_the_enclosing_repo_counts() {
        let dir = tempfile::tempdir().unwrap();
        crate::test_git::TestRepo::init(dir.path()).git(&[
            "config",
            "deltoids.tui.quitOnEsc",
            "false",
        ]);
        let subdirectory = dir.path().join("nested");
        std::fs::create_dir(&subdirectory).unwrap();

        assert!(!parse_config_at("[tui]\nquit_on_esc = true", &subdirectory).quit_on_esc);
    }

    #[test]
    fn a_repo_key_with_no_tui_key_changes_nothing() {
        let toml = "[tui]\nquit_on_esc = false";
        let config = parse_config_for_repo(toml, &repo_keys(&[("quit", "true"), ("color", "red")]));
        assert_eq!(config, parse_config(toml));
    }

    /// The `(name, value)` pairs of a `deltoids.tui` git config section.
    fn repo_keys(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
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
    fn expand_replaces_and_shell_quotes_filename() {
        let out = expand("nvim {{filename}}", &PathBuf::from("/tmp/a.txt"));
        assert_eq!(out, "nvim '/tmp/a.txt'");
    }

    #[test]
    fn expand_keeps_path_with_space_as_one_argument() {
        let out = expand("nvim {{filename}}", &PathBuf::from("/tmp/my file.txt"));
        assert_eq!(out, "nvim '/tmp/my file.txt'");
    }

    #[test]
    fn expand_escapes_embedded_single_quote() {
        let out = expand("cat {{filename}}", &PathBuf::from("/tmp/it's.txt"));
        assert_eq!(out, "cat '/tmp/it'\\''s.txt'");
    }

    #[test]
    fn expand_passes_through_without_placeholder() {
        let out = expand("echo hi", &PathBuf::from("/tmp/a.txt"));
        assert_eq!(out, "echo hi");
    }

    #[test]
    fn expand_leaves_unknown_tokens_verbatim() {
        let out = expand("echo {{other}}", &PathBuf::from("/tmp/a.txt"));
        assert_eq!(out, "echo {{other}}");
    }
}
