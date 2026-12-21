# neofm

A fast, vim-inspired dual-pane file manager for the terminal, built in Rust with
[ratatui](https://github.com/ratatui/ratatui) + [crossterm](https://github.com/crossterm-rs/crossterm).

It takes the two-pane workflow of Midnight Commander and replaces function keys
with Neovim-style motions and operators.

## Install

```sh
cargo install --path . --locked
```

This puts `neofm` in `~/.cargo/bin` (already on your PATH if cargo is). Use
`--locked` so it respects the pinned dependency versions that build on older
Rust toolchains. To uninstall: `cargo uninstall neofm`.

## Build & run

```sh
cargo build --release
./target/release/neofm [start-directory]
```

`cargo run --release -- /path/to/start` works too.

> The committed `Cargo.lock` pins a few transitive crates to versions that build
> on Rust 1.83. On newer toolchains it can be regenerated freely.

## Keybindings

Press <kbd>K</kbd> (or `:help`) inside the app for the full in-app cheat sheet.

### Motions
| Key | Action |
|---|---|
| `h`, `-` | parent directory |
| `j` / `k` | down / up (counts work: `5j`) |
| `l`, `Enter` | enter directory / open file with the system default app |
| `o` | choose how to open a file (bat view, editor, system, custom) |
| `gg`, `G`, `0`, `$` | first / last entry |
| `<C-d>` / `<C-u>` | half page down / up |
| `<C-f>` / `<C-b>` | full page down / up |
| `<C-o>` / `<C-i>` | jumplist back / forward |

### Operators
| Key | Action |
|---|---|
| `dd` / `dj` / `dgg` | delete to trash (current / range / to top) |
| `yy` / `yj` | yank (copy) |
| `Y` / `yP` | copy path of file/dir (or selection) to system clipboard |
| `cc` / `cj` | cut (move on paste) |
| `v` + motions + `d`/`y`/`c` | visual selection, then operate |
| `V` | select all |
| `p` / `P` | paste here / paste into parent |
| `u` / `<C-r>` | undo / redo |

### Search, marks, tabs, panes
| Key | Action |
|---|---|
| `/`, `?` | search forward / backward (incremental) |
| `n` / `N` | next / previous match |
| `m{a-z}` | set bookmark at current entry |
| `'a` / `` `a `` | jump to bookmark |
| `<Tab>` | switch pane |
| `<C-w>h` / `<C-w>l` | focus left / right pane |
| `gt` / `gT` | next / previous tab |
| `s` | sort menu |
| `.` | toggle hidden files |
| `T` | cycle themes (nvim, nord, dracula, gruvbox, solarized) |
| `a` / `A` | create file / directory |
| `R` | rename |
| `x` | extract archive (zip/tar/tgz/...) into a new folder |
| `f` / `:fzf` | fuzzy-find files in the directory tree with embedded fzf |
| `F`, `:grep text` | grep file contents with rg + embedded fzf; Enter opens the match at that line |
| `gl`, `:lg`, `<C-g>` | open lazygit inside neofm (80% of the screen) |
| `q`, `:q` | quit |

Mouse: click to select, double-click to open, scroll wheel to move, shift-click
to toggle selection.

### Ex commands

`:cd [path]`, `:mkdir <name>`, `:touch <name>`, `:rename <name>`, `:delete`,
`:sort name|size|date|type`, `:reverse`, `:filter <text>`, `:hidden`,
`:theme <name>`, `:tabnew`, `:tabclose`, `:mark <char>`, `:marks`, `:undo`,
`:redo`, `:trash`, `:yankpath` (`:yp`), `:help`, `:q`.

Opening files: `:view [command]` (bat by default), `:edit [command]`
(`` $VISUAL ``/`` $EDITOR ``), `:run <command>` (use `{}` as a placeholder for
the file path), and `:open [command]` (system default, or a custom command).
`:run` is also reachable from the `o` menu as "Custom command...". Interactive
commands suspend the TUI, run in the terminal, then restore it.

## Settings

Theme, hidden-file visibility, and sort order are saved automatically and
restored on the next launch. The settings file lives at
`<data dir>/neofm/config` (`~/Library/Application Support/neofm/config` on
macOS, `~/.local/share/neofm/config` on Linux) and looks like:

```ini
theme=nord
show_hidden=false
sort=name
sort_reverse=false
```

You can edit it by hand too; `T`, `.`, and `s` rewrite it when you change those
settings in the app.

## Design

- `src/fs.rs` — directory reading, file metadata, human-readable size/date.
- `src/pane.rs` — per-tab state (cwd, entries, cursor, selection, history, sort/filter).
- `src/ops.rs` — copy/move/delete-to-trash/rename/create plus undo/redo stack.
- `src/app.rs` — event loop and vim state machine (motions, operators, Ex commands).
- `src/ui.rs` — ratatui rendering (panes, status, command line, overlays).
- `src/theme.rs` — five built-in color themes.

Deletes are recoverable — files and whole directories go to neofm's trash and
`u` restores them. Run `:trash` in the app to see the exact path
(`~/Library/Application Support/neofm/trash` on macOS,
`~/.local/share/neofm/trash` on Linux).
