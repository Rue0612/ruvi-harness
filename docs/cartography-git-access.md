# Git access research

Evidence for [`cartography-design.md`](./cartography-design.md) §2. Checked on 2026-12-17 with Git 2.56.1, on the projects' own advisories.

## 1. What we need

Read only: commit to tree, list a tree, read a file, compare two trees. A hostile `.git/config`, `refs` or `alternates` can arrive in an archive, a shared directory or through a sandbox hole, not through `git clone`.

## 2. Advisories, 2023 to 2026

**Git CLI:** none reaches `ls-tree`, `cat-file`, `rev-parse` or `diff-tree`. They need a clone, checkout or submodule:
- [CVE-2024-32002](https://github.com/git/git/security/advisories/GHSA-8h77-4q3w-gfgv), [CVE-2024-32004](https://github.com/git/git/security/advisories/GHSA-xfc6-vwr8-r389), [CVE-2025-48384](https://github.com/git/git/security/advisories/GHSA-vwqx-4fm8-6qc9): code runs on clone or submodule init.
- [CVE-2026-111760](https://github.com/git/git/security/advisories/GHSA-vp2w-7xxj-jvxr): checkout overwrites `.git`. **It reaches `git worktree add`,** which the daemon runs. Fixed in 2.50.2, 2.51.3, 2.52.1, 2.53.1, 2.54.1, 2.55.1 and 2.56.1.
- [CVE-2022-41903](https://github.com/git/git/security/advisories/GHSA-475x-2q3q-hvwq), [CVE-2022-23521](https://github.com/git/git/security/advisories/GHSA-c738-c5qq-xg89): `log`, `archive` and attributes. Fixed in 2.39.1.

**`gix`:** 25 advisories in 2026. These reach reading:
- [GHSA-4c7q-gfc8-47vh](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-4c7q-gfc8-47vh): config trust can be bypassed in a linked worktree, which is how our agents work. `gix` 0.90.0 and older.
- [GHSA-989c-xj77-266r](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-989c-xj77-266r), [GHSA-9phf-8334-3hwv](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-9phf-8334-3hwv), [GHSA-x494-mj8g-cj27](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-x494-mj8g-cj27): crafted packs crash the process, which would be the daemon.
- [RUSTSEC-2025-0140](https://rustsec.org/advisories/RUSTSEC-2025-0140.html) (invalid `String` from dates) and [RUSTSEC-2025-0021](https://rustsec.org/advisories/RUSTSEC-2025-0021.html) (no SHA-1 collision check before 0.71).

**`git2` (libgit2, in C):**
- [GHSA-27m5-gxxh-x79j](https://github.com/libgit2/libgit2/security/advisories/GHSA-27m5-gxxh-x79j) (memory use, fixed in 1.9.5) and [GHSA-wfx7-g85r-q6vw](https://github.com/libgit2/libgit2/security/advisories/GHSA-wfx7-g85r-q6vw) (overflow through a revspec, no fix listed) reach reading.
- [GHSA-54mf-x2rh-hq9v](https://github.com/libgit2/libgit2/security/advisories/GHSA-54mf-x2rh-hq9v): endless loop in `revparse_single`.
- [RUSTSEC-2026-0008](https://rustsec.org/advisories/RUSTSEC-2026-0008.html), [0183](https://rustsec.org/advisories/RUSTSEC-2026-0183.html), [0184](https://rustsec.org/advisories/RUSTSEC-2026-0184.html): unsound Rust wrapper.
- The library is GPL-2.0 with a linking exception, but the crate says MIT or Apache-2.0, so `cargo deny` passes it.

**RustSec has none of the 2026 `gix` and libgit2 advisories,** so `cargo deny` wouldn't warn us.

## 3. Config and trust

- **Git CLI** always reads the repository's config. `-c` wins over it. The ownership check doesn't run with `--git-dir`.
- **`gix`** reads it even with `Options::isolated()`. `gix-odb` alone reads none.
- **libgit2** can't turn off the local level.

A test repository set `core.fsmonitor`, `core.hooksPath`, `diff.external`, `textconv`, `filter.clean`, `core.pager`, `core.sshCommand` and `include.path`. What ran:

| Command | Repository's config | With our `-c` flags |
|---|---|---|
| `ls-tree`, `cat-file --batch`, `rev-parse` | nothing | nothing |
| `diff-tree -p` | `core.fsmonitor` | nothing |
| `diff` | external diff, clean filter | **both** (`--no-ext-diff --no-textconv` stops them) |
| `log -p`, `cat-file --textconv` | textconv | **textconv** |
| `status` | clean filter, fsmonitor | **clean filter** (an empty `--attr-source` stops it) |

- A replace ref makes `cat-file` return the attacker's file, unless you pass `--no-replace-objects`.
- `alternates` are always obeyed.
- Our shim repository avoids all of this: nothing ran, and the real file came back.

## 4. Other tools

- Tools that open repositories they don't trust (Zed, Codex, OpenCode) use the Git CLI with `core.fsmonitor=false`. Codex also uses `gix`, only for its own internal repository. T3 Code uses the CLI without that flag.
- `gix` is for your own repositories: Jujutsu, GitButler, cargo, Starship, Helix, gitui.
- Claude Code is closed, so we couldn't check.

## 5. Speed

12 cores, Git 2.56.1:

| Operation | Cost |
|---|---|
| `rev-parse`, new process | 1.0 to 1.3 ms |
| `cat-file -p`, new process per file | 1.5 to 1.6 ms |
| `ls-tree -r -z HEAD` | 2.5 to 3.1 ms |
| `diff-tree -r --raw`, 20 commits | 3.4 to 6.2 ms |
| One `cat-file --batch` for all | 51 to 75 µs per file |
| Same, inside `bwrap` | 42 ms for 500 files, plus 3 ms to start |

`gix` in the daemon wasn't measured.

## 6. `gix` size

- Ten breaking releases in eight months, one of them yanked.
- 0.91, with the trust fix, needs Rust 1.95.
- New crates: `gix` 88, or 105 with tree diff. `gix-odb` 54. `git2` 12, plus C.

## 7. Where Git runs

In the sandbox, for about 3 ms more once per process. `gix` in the daemon would put hostile packs in the trusted zone.
