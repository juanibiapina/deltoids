# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.24.0] - 2026-12-29

### Added

- TUI: in GitButler mode, `d` on a commit can also uncommit it, and `d` on an applied branch can also uncommit or unapply it. ([#44](https://github.com/juanibiapina/deltoids/pull/44))
- TUI: in GitButler mode, the drop popup names the commits and files that a run left with conflicts.
- TUI: in GitButler mode, `d` on a branch deletes nothing if the branch changed after the popup opened.
- TUI: in GitButler mode, press `r` on an applied branch to rename it. ([#43](https://github.com/juanibiapina/deltoids/pull/43))
- TUI: in GitButler mode, press `o` on a branch with a pull request to open it in the browser. ([#42](https://github.com/juanibiapina/deltoids/pull/42))
- TUI: in GitButler mode, press `m` on an applied branch to stack or unstack it, and on a commit to move it to another branch. ([#45](https://github.com/juanibiapina/deltoids/pull/45))
- TUI: in GitButler mode, press `L` on an applied branch to land it. ([#45](https://github.com/juanibiapina/deltoids/pull/45))
- TUI: in GitButler mode, press `z` on a commit or a branch to show or hide the files it changes, and select a file to see its diff. ([#38](https://github.com/juanibiapina/deltoids/pull/38))

### Changed

- TUI: in GitButler mode, a refused action shows the hint of `but` along with its error.

### Fixed

- TUI: keep GitButler mode working with future versions of `but`, which drop support for `--json` before the subcommand.

## [0.23.0] - 2026-12-24

![deltoids reads Blood](https://raw.githubusercontent.com/juanibiapina/deltoids/main/docs/images/deltoids-reads-blood.png)

### Added

- TUI: in GitButler mode, press `d` on a branch to delete it and its commits. `but undo` brings it back.
- Add support for Blood.

### Changed

- TUI: the discard menu opens over the diff panel and shows its keys in its bottom border, like the drop popup.
- TUI: the Status panel scrolls as one list with one scrollbar, and the mouse wheel moves from the last file to the first branch and back, like `j` and `k`.

### Fixed

- Hunk headers and definitions show a Java or Kotlin declaration instead of the annotation above it.

## [0.22.0] - 2026-12-16

### Added

- TUI: set any `[tui]` key for one repository with `git config deltoids.tui.<key> <value>`, such as `git config deltoids.tui.vcs gitbutler` to open only that repository in GitButler mode. It overrides the same key in `config.toml`.
- `syntax_theme_light` and `syntax_theme_dark` under `[theme]` in `config.toml` set one syntax theme for a light terminal and one for a dark terminal. With `mode = "auto"`, deltoids picks the one that matches the terminal background.
- TUI: show the pull request number and CI state of each GitButler lane, and its title and description in the main view.
- TUI: Shift+J/K scroll a branch's log.
- TUI: select the common base row to see the log from the base down, and press `Enter` to list its commits and review one.
- TUI: `refresh_interval` under `[tui]` reloads a pane without focus on a timer.
- TUI: with `[theme] mode = "auto"`, follow the terminal when it switches between light and dark.
- TUI: press `R` to turn auto refresh of panes without focus on or off for the running TUI. The left column shows `auto refresh` while a timer runs.
- TUI: render Markdown diffs and Mermaid diagrams.
- TUI: custom commands get `DELTOIDS_FILE`, `DELTOIDS_LINE` and `DELTOIDS_COMMIT` in their environment. The line and the commit are only set when there is one.
- TUI: show why a background custom command failed in the footer.
- TUI: `{{line}}` in a custom command expands to the line under the diff cursor, so `nvim +{{line}} {{filename}}` opens the file at that line.
- TUI: in GitButler mode, press `d` on a commit to drop it and its changes.
- TUI: in GitButler mode, press `d` on a file in a commit's review to drop that file's changes from the commit.

### Changed

- TUI: `Tab` and `Shift+Tab` switch focus between the side panel and the main view, in `deltoids tui` and `deltoids pr`. They no longer jump between the changes and the branches, or switch the staged and unstaged diff; use `j`/`k` and `s`.
- Use the dark diff colors of delta in dark mode.
- Show the lines of a new file without the green added background in the pager, the TUI, and the reviewer.
- TUI: a file type change shows the new symlink target or submodule commit under its note instead of a line diff of the old file against the link, and a symlink turned into a file shows the new file's content.

### Fixed

- TUI: custom keys run from the main view of a commit preview in the branches section. They did nothing there.
- TUI: with the main view focused on several files, `{{filename}}` names the file under the diff cursor instead of the file selected in the side panel.
- `deltoids pr`: a pull request stacked on one that has merged shows only its own commits and files. It showed the merged pull request's changes too until it was pushed again, and kept showing them after it merged itself.
- TUI: with `[theme] mode = "auto"` (the default), the "Discard changes" dialog could open on its own at start. The terminal's reply to a second color query arrived as key presses. The TUI now asks the terminal once, before it takes over the screen.
- TUI: a failed GitButler action shows `but`'s error. It showed a note about the `--json` flag.

## [0.21.0] - 2026-12-02

### Added

- Add `deltoids pr`, which opens a GitHub pull request for review in the TUI, with its title and description above its commits and changed files. It reads the commits from your clone when you run it in one, and fetches only what the diff needs otherwise. Other programs can run it in the foreground and get the terminal back when you quit.
- TUI: press `v` to mark a file as reviewed and hide it until it changes again, and `V` to show reviewed files.
- TUI: reword commits.

### Changed

- TUI: `Esc` quits once there is nothing left to back out of. Set `quit_on_esc = false` under `[tui]` in `config.toml` to turn this off.
- TUI: `f` now hides low-value files and collapses low-value hunks together. `F` no longer has a built-in action, so custom keys can use it.
- TUI: repositories open in Git mode unless `vcs = "gitbutler"` is set under `[tui]` in `config.toml`. Running `but` in a repository no longer switches it to the GitButler view.

### Removed

- TUI: the diff pane's title row no longer shows `? help`. Press `?` to open the help popup.

### Fixed

- TUI: a changed file whose content can't be read, such as a blob missing from a partial clone or an untracked file without read permission, now shows the error in its diff pane, and the other changed files are still listed.
- TUI: on Linux, the file watcher no longer watches gitignored top-level directories such as `target/` or `.direnv/`, and no longer follows symlinks out of the repository. Repositories with a direnv Nix environment no longer make it watch the Nix store.
- TUI: `Enter` on a commit or branch in the Status panel opens its review again when the uncommitted changes fail to read.
- TUI: files added with `git add -N` now show up as new files.
- TUI: edits to tracked files inside ignored directories now refresh the diff.
- TUI and pager: files whose text is not valid UTF-8 now show their diff, with invalid bytes replaced as `git diff` shows them, instead of failing with a missing index blob error.

## [0.20.0] - 2026-11-10

### Added

- Library: the `deltoids-jev` crate asks TypeSafe's Jev model what role each hunk plays and how much attention it needs, so other apps can show the TUI's review guidance.
- TUI: press `Enter` on your checked-out branch to review all the commits it adds since its base as one diff.

### Changed

- TUI: one Status panel replaces the Files and Branches tabs. It reads like `but status`: uncommitted changes on top, then your branch with its commits down to the common base, then your other branches. `j`/`k` move across both, and `Tab` jumps between them.
- TUI: in a git repository, the checked-out branch shows the commits it adds since it forked from `origin/HEAD`, `origin/main`, `main`, or its upstream, and how far that target has moved on.
- TUI: unapplied GitButler branches show the age of their last commit.

### Fixed

- Fix word highlights when an edit wraps one line across several or joins several into one: only the words that changed are marked ([#29](https://github.com/juanibiapina/deltoids/issues/29)).
- Fix `.h` files getting no scope context: C headers now diff as C and C++ headers as C++.
- TUI: moving from a summary to a file before the summary finished drawing no longer leaves the diff saying `Rendering…`.
- TUI: after a terminal multiplexer such as Herdr resizes a hidden tab, the screen no longer shows shifted or doubled rows when you come back.
- TUI: a file's tag in the Status panel no longer keeps the selection background after the cursor moves to the branches.

## [0.19.0] - 2026-11-04

### Added

- Reviewer: on small screens, a review opens on the file tree. Swipe left or right over the diff to move to the next or previous file, and swipe right on the first file to return to the tree. Marking a file as viewed moves on to the next file ([#22](https://github.com/juanibiapina/deltoids/issues/22)).

### Changed

- TUI: panes no longer draw a box around themselves. Each pane has a title row with its name, badges, and footer, with a line under it, and one line divides the side panel from the main view. Messages such as lookup results show at the bottom right of the diff.
- TUI: the file list shows one status letter per file instead of a staged and an unstaged column. The letter is green when all of the file's changes are staged, amber when some are, and red when none are, and the Files title counts the files with staged changes.
- TUI and library: git repositories are read with gix, in pure Rust, instead of libgit2. Reading the working tree is about twice as fast in large repositories, and building deltoids no longer needs libgit2.
- TUI: a file moved or renamed without staging shows as a rename in the diff, as it already did in the file list. A file removed from the index and created again shows as one modification.
- TUI: commits with the same timestamp are listed in the order `git log` uses.
- TUI: a change that breaks callers gets a red attention dot instead of a `!` after its tag, and more changes that Jev rates as possibly critical get a red dot.
- Library: `git::Repo::working_tree_diff` returns an error when `HEAD` is damaged, as `working_tree_snapshot` does, instead of diffing against an empty tree.

### Removed

- TUI: the `line X of Y` position in the Diff pane footer.
- Library: `render_tui::render_pane_scrollbar` and `render_tui::pane_inner_height`.

### Fixed

- Reviewer: clicking a file in the tree shows it again after Ctrl+wheel moved to another file. Before, the click did nothing.
- TUI: custom commands, such as an `e` bound to an editor, run on the selected file in a commit or branch review. Before, they did nothing there.
- TUI: saving a file while the TUI reads the working tree no longer crashes it with a bus error (SIGBUS).

## [0.18.0] - 2026-10-27

### Added

- TUI: rest the pointer on a symbol in the diff, or press `i` on the picked one, to see its type and docs from the language server.
- TUI: a file's definitions list its public interface first, then restricted and private definitions, each under a heading, for Rust, Go, Python, JavaScript, and TypeScript.
- TUI: changed definitions are tinted by their marker: added ones green and removed ones red, like lines in the diff, and modified ones amber. Set `definition_changed_bg` under `[theme]` to change the amber.
- Library: each tree-sitter grammar is an optional `lang-<name>` cargo feature, all on by default, so an app that embeds deltoids can leave out grammars it does not need ([#11](https://github.com/juanibiapina/deltoids/issues/11)).

### Changed

- TUI: `h` and `l`, and the Left and Right arrows, pick the previous and next symbol in the diff, instead of `b` and `w`. They no longer switch side panels; use `Tab` or `Shift+Tab`.
- TUI: clicking a row in a summary or a file's definitions selects it. Double-click it, or press `Enter`, to open the diff there.

### Removed

- TUI: the `\` toggle for interleaved diff lines. Changed lines always show all removed lines, then all added lines.

### Fixed

- Library: the `deltoids` crate declares its MIT license, so license checkers such as cargo-deny no longer report it as unlicensed ([#11](https://github.com/juanibiapina/deltoids/issues/11)).

## [0.17.0] - 2026-10-26

### Changed

- TUI: file names in the Files panel use the default color. The status letters still show each file's change and staging state.
- TUI: selecting a directory, or the first row of a commit or branch review, shows a summary instead of all its diffs: each file's status, line counts, review tag, and comment count, then the functions, types, constants, sections, and keys its change added, removed, modified, renamed, or moved, with their signatures, and the imports, comments, and code it changed between them. Press `o` to see a file's definitions instead of its diff, with the unchanged ones around the changes, or a summary's diffs. Click a row or press `Enter` on it to open the diff there.
- TUI: the Files and Branches panels share the left column as tabs, each at full height. The panel's border lists both tabs; press `Tab`, or click a tab, to switch.
- TUI: a commit or branch review is the only tab while it is open. `Esc` closes it and returns to the Branches panel.
- TUI: when a clean working tree gets changes, the Files tab comes back and becomes the current tab.
- TUI: the definitions and callers list shows only answers on changed lines under "In this diff". Answers on unchanged lines of a changed file move to "Outside the diff".
- Change the `zenburn` syntax theme's colors, and add the `InspiredGitHub`, `base16-eighties.dark`, `base16-mocha.dark`, `base16-ocean.dark`, and `base16-ocean.light` syntax themes.

### Removed

- Remove loading custom syntaxes and themes from bat's cache (`bat cache --build`).
- Remove the `Visual Studio Dark+` syntax theme.
- Remove support for `BAT_THEME`. Set `syntax_theme` under `[theme]` in the config file to choose a syntax theme.
- TUI: remove the panel numbers and the `0`, `1`, and `2` keys. Click the main view to focus it. Custom commands can now use these keys.

### Fixed

- TUI: rust-analyzer started for code navigation no longer makes `cargo build` and `cargo test` wait. It builds in its own `target/rust-analyzer` directory and skips its startup `cargo check`.
- TUI: fix code navigation in repositories with many folders, where rust-analyzer stayed at 100% and found nothing. deltoids now tells language servers which files changed, including edits made while the terminal is in the background.
- TUI: the language server mark in a file's header turns ready as soon as indexing ends, without waiting for a key press.
- TUI: `r` lists where any symbol is used, including constants, enum variants, types, and fields. A function's callers include calls through a trait, such as calls in generic code, and leave out calls to other implementations.
- TUI: fix commits and branch reviews that stayed on `Loading…` after a GitButler rebase left conflicted commits. A conflicted commit now shows its auto-resolved change, as GitButler does.
- diff: Rust module docs (`//!`, `/*!`) directly above a function no longer count as that function's docs. An edit to them gets no function breadcrumb and no longer pulls the whole function into the hunk.

## [0.16.0] - 2026-10-21

### Added

- TUI: a commit or branch review in the Files panel starts on a row for the commit or branch above its file tree. Selecting it shows each commit's id, author, date, and full message in the main view. While you review, the Branches panel stays on the reviewed commit or branch, and `Esc` there closes the review.
- TUI: click a directory's arrow in the Files panel to fold or unfold it.
- TUI: double-click a branch or commit in the Branches panel to open it, as `Enter` does.
- TUI: press `F` to collapse test, comment, and import hunks in the diff, even inside files that `f` keeps.
- TUI: jump to definitions (`Enter`) and callers (`r`) from the diff through language servers such as rust-analyzer, gopls, and typescript-language-server, and go back with `Ctrl+o`. The diff pane's border now names the current file and shows its language server's state. Configure servers with `[lsp.<language>]` in `config.toml`.

### Changed

- TUI: repositories GitButler manages get the GitButler view on any branch, including single-branch mode, where no `gitbutler/workspace` branch exists.
- TUI: `Enter` on a commit in a branch's commit list opens it in the Files panel, as in a GitButler workspace. `Esc` in Files returns to the working tree.
- TUI: the help popup groups keys by where they apply and lists every mouse gesture in its own section. It spreads into columns on wide terminals and scrolls with `j`/`k` when it does not fit.
- TUI: the Files and Branches panels keep their size when you switch between them. Files takes two thirds of the column.
- TUI: hide the Files panel when the working tree has no changes and no review is open. Branches fills the column until changes appear.

### Fixed

- TUI: fix the TUI freezing and using a full CPU core when you open a commit or switch panels before its preview finishes loading.

## [0.15.0] - 2026-10-14

### Added

- TUI: in a GitButler workspace, press `Enter` on a commit to review it in the Files panel, or on an applied branch to review all its commits as one diff, with Jev tags and comments. `Esc` returns to the working tree.

### Changed

- TUI: a commit's preview reads like `git show`: its id, author, date, and message above the diff of every file it changes.
- TUI: in a GitButler workspace, the Branches panel becomes a Workspace panel that shows the workspace's branches like `but status`: each stack's branches with their commits, closed by the common base. Unapplied branches are listed below. Select a commit to preview it. A branch's log stops at the base. `Enter` on an unapplied branch lists its commits.

## [0.14.0] - 2026-10-13

### Added

- Add support for Kotlin.
- TUI: a lazygit-style layout. Numbered panels for Files and Local branches stack on the left, and the main view on the right shows what the focused panel selects: a file's diff, a branch's log, or a commit's diff. Press `1` or `2` to focus a panel and `0` for the main view, and `Tab`/`Shift+Tab` (or `h`/`l`) to switch panels. `Enter` on a file focuses its diff, and on a branch or commit drills into its commits or files; `Esc` backs out. In the main view, `Tab` switches the staged and unstaged diff.
- TUI: directory rows show an open-directory arrow.
- TUI: fold and unfold directories in the Files sidebar with Enter.
- TUI: add shortcuts to stage and discard changes in git.
- TUI: show staged and unstaged changes separately, and press `s` to switch between them when a file or directory has both.
- TUI: press `z` on a diff line to expand its hunk one scope level (the enclosing function, class, section, or the whole file), and `x` to shrink it back. From the Files sidebar, `z` and `x` act on every hunk of the selected file or directory.
- TUI: file headers show the file's language, or mark files whose language has no scope context.
- review: the diff scrollbar marks where the added and removed lines are.
- review: the file tree shows each file's added and removed line counts after its name.
- review: hold Ctrl or Shift and scroll over the diff to step through the files in the sidebar, like the TUI.
- TUI: the Files sidebar tags each file with its kind of change and an attention dot and mutes tests, comment-only changes, import-only changes, and lockfiles. Press `f` to hide low-value files. Tags end in `!` for changes that break callers. With `TYPESAFE_API_KEY` set, TypeSafe's Jev model judges every hunk, and hunk headers show its tag.
- TUI: tag changes to agent instructions, skills, and prompt files as `agents`.
- TUI: support GitButler workspaces. Files shows all uncommitted changes in one column, Branches lists GitButler's branches with applied ones first, and discard goes through `but`, so `but undo` brings changes back.

### Changed

- TUI: performance improvements
- TUI: copied review comments contain only each comment's file, line, quoted code, and note, without agent instructions.
- TUI: a selected file opens scrolled to its first hunk, with the first change on screen.
- TUI: the Files sidebar footer shows only the total added and removed line counts, in green and red.
- review: show one file at a time, or every file in a directory when you click it in the sidebar, in a pane that scrolls on its own. A directory's arrow folds it.
- review: the file tree shows each file's change letter on the left, coloured like the TUI.
- web: the header stays in place while you scroll, instead of sliding away and back as you move through a diff.
- review: files open instantly after a pull request loads, because the reviewer fetches and draws every file in the background, starting with the files you select. The engine starts downloading as soon as the page opens. Without a GitHub token, background fetching stops early to keep requests available for files you open.

### Removed

- Remove agent traces: Traces mode in the TUI, the `edit`, `write`, and `serve` subcommands, and the pi and Claude Code plugins. Uninstall the plugins with `pi remove https://github.com/juanibiapina/deltoids` and `claude plugin uninstall deltoids@deltoids`. Recorded traces in `$XDG_DATA_HOME/edit/traces` (default `~/.local/share/edit/traces`) can be deleted.
- TUI: `deltoids tui` no longer renders without a terminal.
- review: remove the "Loaded N/M files" status line above the diff.
- review: remove the PR title, file count, and reviewed progress above the diff.
- review: remove the status badge and the sticky header bar from each file. The file path and a rename line now sit at the top of the diff and scroll with it, as in the TUI.

### Fixed

- TUI: git-crypt encrypted files show a text diff instead of "Binary file".
- TUI: the diff keeps its scroll position when a refresh only changes other files.
- TUI: restore the terminal when deltoids is killed with `killall deltoids`, SIGHUP, or SIGQUIT.
- diff: a field added just before a new `impl` (or other new scope) keeps its enclosing struct as context instead of showing the new scope's breadcrumb.
- diff: hunks no longer drop, repeat, or overlap lines around deleted scopes, new scopes, and hunk edges.

## [0.13.0] - 2026-10-02

### Added

- review: the file tree highlights the file you are currently reading and follows along as you scroll, keeping the highlighted row in view, so you always know where you are in the pull request.
- serve + review: hunks are separated by a divider showing how many unchanged lines are hidden between them, so you can tell how much of a file is skipped. In the browser reviewer, click a divider to reveal those lines in place — the hunks then merge into one continuous view.
- review: mark a file as viewed to fold its diff away and keep it from pulling your attention. Marks are remembered per pull request and clear automatically when a new commit changes that file. Viewed files are hidden by default (both their diff and their file-tree row); a toolbar toggle brings them back, shown dimmed, and a "N of M reviewed" progress line with a Clear button tracks how far along you are.
- syntax themes: choose the syntax highlighting theme on every surface. Set a default with `[theme] syntax_theme = "..."` in `config.toml` (honored by the pager, TUI, and `serve`), press `t` in the TUI to switch live from a list, or pick one from the toolbar selector in the browser reviewer. Tokyo Night is bundled and available everywhere; in the reviewer your choice is remembered and first-time visitors get Tokyo Night on dark or GitHub on light.
- review: switch the browser PR reviewer between dark and light themes with a toolbar button; your choice is remembered and first-time visitors match their system setting.
- diff: add support for SQL
- TUI: press `\` to toggle how changed lines are laid out, between grouped (all removed, then all added) and interleaved (each removed line next to its replacement). The Diff pane footer shows the current mode.
- TUI: green and red marks beside the diff scrollbar show additions and removals across the displayed diff in Files and Traces mode, including changes offscreen. Split-color marks show both at the same position.
- TUI: Shift+wheel steps through files in Files mode and edits in Traces mode, one item per wheel tick when the terminal forwards Shift+wheel.
- TUI: Leave review comments on diff lines, in both the working-tree diff and the trace browser (`c` to write, `d` to delete), and copy them all with `y` as a single prompt to hand to a coding agent. In the working-tree diff, comments follow their line as you keep editing and are marked outdated when the line moves on. Press `D` to clear every comment at once.

### Changed

- TUI: Traces entries show filenames followed by muted parent directories; descriptions remain in the detail header.
- TUI: always opens in Files mode, including in a clean repository or outside Git. Press `[` / `]` to switch to Traces.
- review: the browser PR reviewer now lives at its own address, `review.deltoids.dev`. It works exactly as before; you will re-enter your GitHub token once on the new site.
- review: the browser PR reviewer no longer shows a line number on every diff row, freeing horizontal space and keeping columns aligned; each hunk still shows its starting line number in the header, and a toolbar button brings the per-row numbers back.
- review: the browser PR reviewer now fills the full width of large and ultrawide screens instead of centering in a fixed column, so diffs and the file tree use the available space.
- review: the changed-files list is now a collapsible tree grouped by folder, with file-type icons and a status letter per file. Clicking a file jumps to its diff and keeps it in view while the rest load.
- serve: long lines now wrap on screen, so reviewing a diff on a phone needs no horizontal scrolling. Two buttons in the reviewer let you switch back to unwrapped lines and pick one of three font sizes; both choices are remembered.
- TUI: `j` / `k` now step between diff lines in the diff pane, so the cursor marks the line a comment attaches to; `Shift+J` / `Shift+K` and PgUp / PgDn still scroll.
- agent tools: Remove the line-anchored read and edit commands and the corresponding pi edit mode.
- TUI: Esc no longer quits; press q to quit from anywhere.
- review: the browser PR reviewer's header is now a single compact row at every width. On phones the display controls fold into a settings menu and the PR field tucks away after a PR loads; on wider screens every control stays inline, one tap away.
- review: the header slides out of the way as you scroll down into a diff and returns the moment you scroll up, so more of the screen shows code.

### Fixed

- TUI: Files uses less CPU while idle and while files are being edited, and still refreshes after commits and staging changes. Automatic refresh failures are shown and retried.
- TUI: Traces uses less CPU when another project records edits and preserves cached diffs and review position as histories update.
- TUI: Background windows pause refreshes until focus returns, and unchanged idle windows stop redrawing.
- review: the toolbar's line-number toggle now lights up when row line numbers are shown, not when they are hidden, so its highlight matches the other display toggles.
- diff: a line comment no longer bleeds its gray color onto the lines below it in C, C++, JavaScript, Python, and Ruby; code after a comment is highlighted as code again.
- diff: When a new section or function is inserted above another change, the hunks no longer overlap. The surrounding region now appears once, in order, with correct line numbers below the insertion.

## [0.12.2] - 2026-07-31

### Fixed

- diff: changes inside `export const f = () => {}` and `export function f()` now show the comments written above the function, like every other function shape. Editing only those comments keeps the function as the hunk's context too.

## [0.12.1] - 2026-07-21

### Added

- serve: new `deltoids serve` command runs a small web app for reviewing your edits from a phone. It shows every edit across all your projects; open a session and swipe right/left to move between edits, each auto-centered on the change, and new edits pop up live.

### Fixed

- edit: extra fields in an edit request are now ignored instead of failing the edit, so a stray field the model adds no longer rejects the whole change.
- TUI: the Files view no longer crashes with "file changed before we could read it" when files change while it re-diffs; it keeps the current view and refreshes on the next stable moment. On startup it shows a brief "Loading…" and settles into the live diff.

## [0.12.0] - 2026-07-09

### Added

- TUI: Add support for custom commands.
- TUI: The Files sidebar status colors (stage columns, file/directory name tint, and `+N`/`-N` counts) are now themeable via `[theme]` overrides in `config.toml`.
- TUI: Files sidebar directory rows now show name-based icons (`bin`, `.github`, `node_modules`, …), matching lazygit; unnamed directories keep the folder glyph.
- First-class support for symlinks.

### Changed

- TUI: Reworked the Files sidebar styling.
- TUI/pager: A rename now shows as a single `old → new` entry instead of a separate delete and add.
- TUI: A file type change (regular ↔ symlink) now shows as a single row instead of a separate delete and add.
- TUI: Untracked files now show `??` in the Files sidebar stage field, matching `git status`.

### Fixed

- TUI: A failed Files build now shows the error in the diff pane instead of blanking to "No local changes.", so a real failure is no longer indistinguishable from a clean tree.
- TUI: A binary file change no longer blanks the Files sidebar. Binary files are listed like any other change (with a `(binary)` badge and no line counts) and show a "binary file" placeholder in the diff pane.
- TUI: A submodule change (commit bump, add, delete, or type change) no longer blanks the Files sidebar with a "missing index blob" error. Submodules are listed like any other change (with a `(submodule)` badge and no line counts) and show a `Submodule <old> → <new>` placeholder in the diff pane.
- A repointed symlink no longer aborts the pager or TUI with a "missing index blob" error.
- Files managed by a git content filter (such as git-crypt) now render like any other file, with full highlighting and breadcrumbs, instead of aborting the pager or TUI with a "missing index blob" error.
- diff: Diffs now show the same added and removed lines as `git diff`; an edit plus new functions or tests beside it renders as one hunk that names their shared parent scope in the breadcrumb.
- diff: Syntax highlighting now carries across every line shown in a hunk, so multi-line constructs like block comments and strings stay correctly colored throughout.

## [0.11.1] - 2026-07-04

### Fixed

- diff: New functions or tests added right next to an edit are no longer dropped from the diff. Each brand-new function, method, or labeled test block (Jest/Mocha `it(...)`, Go `t.Run(...)`, RSpec `it "…" do`) now renders in its own hunk, even when several are added at once.
- diff: An edit on an outer block alongside edits in a nested inner block no longer duplicates the shared lines across two overlapping hunks; they now render as a single hunk.
- diff: A hunk that merges changes at different nesting depths now names the lowest common ancestor of the changed lines in its breadcrumb instead of the deepest inner scope, so a scope that does not contain every change is no longer shown.
- diff: Breadcrumbs no longer include block-only wrapper calls such as RSpec `expect { … }`/`subject { … }` or JS `beforeEach(() => {})`. Named test blocks and rake `namespace`/`task` still show.
- diff: A new function or test whose body matches an edited neighbour's no longer has its tail lines rendered twice; each new block renders exactly once.

## [0.11.0] - 2026-07-02

### Changed

- edit: The text-mode `edit` tool now takes a single replacement instead of an array.
- hashedit: Ops no longer take a per-op reason; give one reason for the whole edit.
- traces TUI: Reworked the entry list, header, and diff view for a cleaner layout.

### Fixed

- pager: Syntax highlighting now matches the TUI Files tab.
- TUI: The focused pane's scrollbar now matches its border accent color instead of staying blue.

## [0.10.0] - 2026-07-01

### Added

- diff: Syntax highlighting now works for any bundled syntect syntax (e.g. Dockerfile), independent of tree-sitter scope support.

### Changed

- The `review` and `traces` UIs are unified into a single `deltoids tui` (also opened by running `deltoids` in a terminal), showing the working-tree diff and the trace browser.
- TUI: Long diff lines wrap onto continuation rows instead of being cut off at the pane edge.
- TUI: Mouse-wheel scrolling moves in proportion to the gesture instead of jumping too far.
- TUI: The sidebar resizes with `<`/`>` or by dragging the divider, opens a bit wider by default, scales with the terminal, and never disappears on narrow terminals.
- TUI: The file sidebar lists files and folders interleaved alphabetically (matching lazygit) instead of grouping folders first.

### Fixed

- TUI: Faster scrolling and startup on large diffs and working trees.
- TUI: A focused panel's tab-strip border is now a single continuous colour instead of showing stray blue segments between the tab labels.
- pager: Hunks with no enclosing function now get a line-number box, so consecutive hunks are visibly separated (e.g. in lazygit).

## [0.9.0] - 2026-06-23

### Added

- review TUI: The sidebar is now resizable. Use `<`/`>` to narrow/widen it, or drag the divider between the panes with the mouse.

### Changed

- traces TUI: Entries pane now shows the filename first with a dimmed reason, instead of reason only.
- diff: Reworked how hunks grow their surrounding context, fixing a range of edge cases where edits inside wrapped statements, calls, and literals showed too little (or too much) context.

### Fixed

- tui: fix freeze with blank screen at 100% on macOS.
- diff: Wrapping a function body in a new call expression (e.g. `withDORetry(() => { ... })`) no longer duplicates the added lines in a ghost second hunk.

## [0.8.1] - 2026-05-27

### Fixed

- pi plugin: Steer model to use `read` (not `hashread`) for skill files in hash mode.
- diff: Replacing a function body with code containing nested callbacks (arrow functions, call expressions) no longer drops the added lines from the hunk.

## [0.8.0] - 2026-05-22

### Added

- tui: Mouse support in `deltoids traces` and `deltoids review`

### Fixed

- diff: Deleting lines inside a class-level decorator (e.g. `@Module({...})`) no longer produces an empty diff.
- diff: Method renames no longer split across two hunks when a new wrapper method is added nearby.
- diff: Scope expansion for a function body edit now includes leading doc comments and attributes (`///`, `#[inline]`, etc.) in the hunk context.

## [0.7.0] - 2026-05-18

### Added

- cli: `deltoids -v` / `deltoids --version` print the version.
- Add support for [hashedit](https://blog.can.ac/2026/02/12/the-harness-problem/) (line+hash anchored edits). Enable in the pi extension by setting `DELTOIDS_EDIT_MODE=hash`.
- pi: Add custom `renderCall`/`renderResult` for the `hashread` tool so it shows a collapsible box (first 10 lines, expandable) matching Pi's built-in tool chrome.

### Changed

- diff: Large functions no longer cliff from full context to 3-line context at 200 lines. Changes within 100 lines of each other merge into a single hunk, with up to 100 lines of context before and after. A 500-line function with changes spread every 80 lines now shows the entire function in one hunk instead of fragmenting into tiny disconnected pieces.
- tui: Pane titles in `deltoids review` and `deltoids traces` now use lazygit-style dash padding (e.g. `─[1]─Entries─`) so the title blends into the rounded border instead of leaving gaps.
- pi: Clear inherited renderers (`renderCall`, `renderResult`, `renderShell`) from `edit`, `write`, and `read` overrides so Pi's `ToolExecutionComponent` falls back to the built-in renderers by name. Previously the spread copied stale closures; now Pi resolves the renderer fresh from the built-in tool definition, showing the standard colored boxes with diff previews and syntax-highlighted content.
- pi: Migrate extension imports from deprecated `@mariozechner/pi-coding-agent` / `@mariozechner/pi-tui` to `@earendil-works/pi-coding-agent` / `@earendil-works/pi-tui`.

## [0.6.0] - 2026-05-09

### Added

- claude-code: Add Claude Code plugin
- diff: Add Terraform scope support. Edits inside a `block` (`resource "aws_s3_bucket" "logs"`, `variable "region"`, `module "vpc"`, …) anchor the hunk on the block and produce a breadcrumb naming the block by its type plus its string labels. Multi-line `tuple` (`[ … ]`) and `object` (`{ k = v … }`) literals act as data-tier scopes so the binding line and surrounding entries stay visible when an edit lands inside one of them — including the common case where the edit sits in a tuple/object inside a block too large to expand on its own.
- diff: A comment or attribute above a function/class now anchors the hunk on that function/class instead of its parent.

### Changed

- edit/write/traces: Rename the `summary` field to `reason` on edit/write requests, individual `edits[]`, and stored trace entries (CLI flag is now `--reason`). Old traces still load via a `summary` alias.
- traces: Trace ids may now be any safe string up to 128 chars (previously ULID-only), so external integrations can key traces on their own session ids (e.g. Claude Code's `session_id`).

## [0.5.0] - 2026-05-08

### Added

- Add `deltoids review` TUI for reviewing diffs.

### Changed

- Collapse the toolkit into a single `deltoids` binary with subcommands `pager`, `review`, `edit`, `write`, `traces`, shipped as one homebrew formula (`brew install juanibiapina/taps/deltoids`) and one shell installer. Plain `deltoids` (no subcommand) still runs the pager when stdin is piped, so existing `git config core.pager 'deltoids | less -R'` setups keep working.
- diff: Expand hunk context for multi-line literals so the binding line stays visible, matching the existing JSON/TS-config/YAML behaviour.
- diff: Anchor hunks on callbacks where the first argument is a string (`describe("…", () => {})`, `it "…" do … end`, `t.Run("…", func(…) {})`, `app.get("/…", () => {})`, `it("…", function() … end)`, …) and show the call in the breadcrumb so changes inside test cases, subtests, and route handlers locate themselves by suite/route even when the surrounding callback body is too large to fit in the hunk. Unlabeled callbacks (`xs.map(x => …)`, `Promise.then(…)`) still anchor on their enclosing named function as before.
- review: Remove the `Space` page-down shortcut (use `PgDn`).

## [0.4.0] - 2026-04-30

### Added

- Add `[theme] mode = "light" | "dark" | "auto"` to select the built-in light/dark palettes.

### Fixed

- Use the same light/dark mode for syntax-theme fallback and diff/UI colors.
- Fail with a clear `git fetch` hint when a diff references blobs missing from your local repo (e.g. `gh pr diff` for an unfetched PR). Previously rendered an empty or misleading diff.

## [0.3.0] - 2026-04-30

### Added

- Add public `Snapshot` and `DiffOp` types for line-level diffs without tree-sitter scope expansion. `Snapshot::compute(original, updated)` runs the line-level engine once and exposes `ops()`, `unified_text()`, and `align_old_to_new(line)`. `Diff::snapshot()` exposes the underlying snapshot.
- Detect languages from shebang lines, filenames, and modelines (e.g. a Bash file named `script`).

### Changed

- Hide `syntax::ParsedFile` internals behind a small interface. Public methods: `ParsedFile::parse(path, source)`, `enclosing_scopes(line)`, `is_structure(&scope)`, and `is_data(&scope)`.
- Extract the line-level diff engine from `scope.rs` into a private `engine` module. `Diff` now owns a `Snapshot` and delegates to it for raw ops and unified text. The scope planner and hunk builder consume `engine::DiffOp` instead of an inline copy.
- Swap the line-level diff backend from `similar` to `gix-imara-diff` with the Histogram algorithm and imara's line postprocessing. Hunks and unified text are produced by the same shared backend.

### Fixed

- Fix a bug where a `Delete` op spanning a partial scope plus one or more fully-deleted sibling scopes silently dropped every line beyond the first scope from the engine's hunks. The planner now walks the full delete range and emits one range per scope it intersects, so every removed line is accounted for in some hunk.
- Holding `j`/`k` in the trace browser TUI no longer falls behind the keyboard. The input loop now drains every buffered event into one batch and applies the whole batch before the next redraw, so a key-repeat burst collapses into a single redraw at the end of the burst instead of one redraw per repeat.

### Removed

- Remove the `syntax::parse_file` free function (replaced by `ParsedFile::parse`).
- Make `syntax::ParsedFile` internals private: `tree`, `structure_kinds`, `data_kinds`, `promoted_kinds`, and `function_body_kinds`.

## [0.2.0] - 2026-04-27

### Changed

- Rework the scope model into two tiers per language. Named code structures (functions, classes, tables, headings) anchor hunks with innermost strategy; data containers (JSON/TS `object`/`array`, YAML `block_mapping`/`block_sequence`) fall back with outermost-fit strategy. Small JSON/YAML diffs now render as a single hunk covering the whole root container. Breadcrumb boxes show only named structures, so JSON/YAML configs render with no box.
- Recognise JS/TS class fields and lexical declarations whose value is an arrow function or function expression as scopes. Changes inside `foo = async () => { ... }` (class field) or `const foo = () => { ... }` (top-level) anchor on `foo` for both the breadcrumb and the hunk range. Anonymous arrow callbacks and non-function fields are not promoted.

### Fixed

- Fix a bug where diff did not show when adding a line at end of file.
- Fix a bug where newly added files showed nested ancestor scope boxes.
- Fix a bug where a new sibling pair inserted next to a modified pair (JSON/YAML/JS/TS) was dropped from the rendered diff.
- Fix a bug where added lines could be lost when a Replace op spanned two top-level JSON pairs with different keys.
- Renames or arrow-to-method conversions after an earlier line-shifting edit no longer produce a duplicate hunk anchored on the new scope. Rename detection now uses diff-op alignment rather than absolute line position.
- Changes inside a method no longer climb to the enclosing class when the change spans more than one method or the inner method exceeds `MAX_SCOPE_LINES`. The hunk anchors on the inner method (or falls back to default 3-line context with the method as the breadcrumb) instead of leaking unrelated sibling methods into the hunk.
- Changes on method-level decorator lines (`@Cron(...)`, `@EventPattern(...)`, etc.) anchor on the method they decorate instead of the enclosing class. Class-level decorators (`@Injectable()`) anchor on the class.
- Functions declared inside another function body (e.g. `fn inner` inside `fn outer`, or `const inner = () => {}` inside a class method) are treated as local helpers and no longer steal the hunk anchor from the enclosing named container. Top-level functions, class methods, class arrow-fields, and top-level `const f = () => {}` continue to be anchors.

## [0.1.0] - 2025-04-23

Initial beta release.

### Added

- Add `deltoids`, a diff filter with tree-sitter scope context.
- Add `edit`, a file edit tool for coding agents.
- Add `write`, a file write tool for coding agents.
- Add `edit-tui`, a trace browser TUI.
- Add the pi plugin for agent integration.
