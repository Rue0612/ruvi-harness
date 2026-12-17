# Git access for cartography and memory anchors: research

**Status:** evidence for [`cartography-design.md`](./cartography-design.md) §2,
which holds the options, the recommendation and the decision. Nothing here is
decided.

Facts checked on 2026-12-17 on primary sources: the
[RustSec advisory database](https://github.com/rustsec/advisory-db) (HEAD of
2026-12-16), the GitHub advisories of
[`GitoxideLabs/gitoxide`](https://github.com/GitoxideLabs/gitoxide/security/advisories),
[`git/git`](https://github.com/git/git/security/advisories),
[`libgit2/libgit2`](https://github.com/libgit2/libgit2/security/advisories) and
[`rust-lang/git2-rs`](https://github.com/rust-lang/git2-rs/security/advisories),
the [crates.io API](https://crates.io/api/v1/crates/gix), upstream source and
docs, and local tests with git 2.56.1. The previous citation
(`hol.org/blog/gix-150678-trust-bypass`) returned HTTP 403 to `curl`, so it
could not be verified and is dropped; the official advisory it most likely describes is
[GHSA-4c7q-gfc8-47vh](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-4c7q-gfc8-47vh).

## 1. What the harness needs

Read-only: resolve a commit to its tree id (`rev-parse`), list a tree
(`path`, mode, blob id), read blob bytes, and list changed paths between two
trees. Not needed: clone, fetch, checkout, submodules, diff text, status. (The
daemon's `worktree add`, `commit` and `status` stay on the git CLI either way;
see `crates/ruvi-harnessd/src/worktrees/`.)

Who controls the bytes: the **objects** of any repository the user pulls, and
whatever an agent can write inside its own worktree. Zone C mounts `.git`
read-only (`ARCHITECTURE.md`, Tier 1), so a hostile `.git/config`, `refs` or
`objects/info/alternates` reaches us through an unpacked archive, a shared
directory or a sandbox gap, not through `git clone`.

## 2. Security record, 2023–2026

"Read-only reach" means: can it trigger through `rev-parse`, `ls-tree`,
`cat-file` and a tree-to-tree diff on an untrusted repository?

**git CLI** (`git/git` published advisories). All 2024–2026 code-execution
entries need clone, checkout or submodule init, not reading:

| Advisory | Summary | Read-only reach |
|---|---|---|
| [CVE-2024-32002](https://github.com/git/git/security/advisories/GHSA-8h77-4q3w-gfgv) (critical), [CVE-2024-32004](https://github.com/git/git/security/advisories/GHSA-xfc6-vwr8-r389) | RCE on recursive clone (case-insensitive FS with symlinks); RCE on local clone | No |
| [CVE-2025-48384](https://github.com/git/git/security/advisories/GHSA-vwqx-4fm8-6qc9) | Config value with trailing CR; submodule init checks out to the wrong path and runs a hook | No |
| [CVE-2026-111760](https://github.com/git/git/security/advisories/GHSA-vp2w-7xxj-jvxr) (high, 2026-11-10) | Crafted trees overflow the cache-entry name length; checkout overwrites `.git`, then `git status` runs `core.fsmonitor`. Fixed in 2.50.2, 2.51.3, 2.52.1, 2.53.1, 2.54.1, 2.55.1, 2.56.1 | No for reading; **yes for `git worktree add`**, which the daemon already runs |
| [CVE-2022-41903](https://github.com/git/git/security/advisories/GHSA-475x-2q3q-hvwq), [CVE-2022-23521](https://github.com/git/git/security/advisories/GHSA-c738-c5qq-xg89) | Heap overflow in `log --format` / `archive`; `.gitattributes` parser overflow. Both fixed in 2.39.1 (2023-01) | No (`log`, `archive`, attribute-reading commands only) |

No `git/git` advisory in this period concerns `ls-tree`, `cat-file`,
`rev-parse` or `diff-tree`. The current git (2.56.1 here) is in the patched set;
the daemon needs a version floor (decision 3 in the design doc).

**gix** (25 advisories in `GitoxideLabs/gitoxide` dated 2026-04-25 to
2026-11-23; the crate is at 0.91.0). Those that matter for reading:

| Advisory | Summary | Read-only reach |
|---|---|---|
| [GHSA-4c7q-gfc8-47vh](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-4c7q-gfc8-47vh) (2026-11-23) | Config **section-trust** can be bypassed: `Trust::Reduced` state goes stale after open; some accessors ignore trust. Preconditions include a linked-worktree admin dir `.git/worktrees/<id>` whose `core.worktree` points at a path the user does not own, which is the layout of agent worktrees. `gix` ≤ 0.90.0, `gix-config` ≤ 0.62.2, fixed after those | **Yes**, on open and config read |
| [GHSA-q54r-jf2p-rfr2](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-q54r-jf2p-rfr2) (2026-10-22), GHSA-f26g-jm89-4g65 (CVE-2026-40034), GHSA-j5gm-p573-w4wq | Same family: untrusted `.git/config` honored for `core.protect*`, `.gitmodules` `update = !command`, `gpg.minTrustLevel` | Not for these settings; shows the trust filter has been missing in several accessors |
| [GHSA-989c-xj77-266r](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-989c-xj77-266r), [GHSA-9phf-8334-3hwv](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-9phf-8334-3hwv), [GHSA-x494-mj8g-cj27](https://github.com/GitoxideLabs/gitoxide/security/advisories/GHSA-x494-mj8g-cj27) | Crafted `commit-graph`, pack `.idx` or pack delta data panics or exhausts memory (`gix-commitgraph` ≤ 0.41, `gix-pack` 0.76–0.77, `gix-pack` ≤ 0.68) | **Yes**: process abort, in-process that is the whole daemon |
| [RUSTSEC-2025-0140](https://rustsec.org/advisories/RUSTSEC-2025-0140.html) (CVE-2026-0810), [RUSTSEC-2024-0359](https://rustsec.org/advisories/RUSTSEC-2024-0359.html) | `gix-date` can build a non-UTF-8 `String` (UB); `gix-attributes` unsound `kstring` use | Yes (commit dates) / attributes only |
| [RUSTSEC-2025-0021](https://rustsec.org/advisories/RUSTSEC-2025-0021.html) (CVE-2025-31130) | No SHA-1 collision detection before `gix` 0.71 | Integrity of blob ids |
| 18 more (submodules, symlink checkout, transports, credentials, `.mailmap`, clone-time pack panics) | Checkout, network or submodule paths | No |

Gap in rule 2: the RustSec database has **none** of the 2026 GHSAs above (it
has entries for 10 `gix-*` crates and `gitoxide-core`, the last one from
2025-12-29, and none for the umbrella `gix` crate). `cargo deny check advisories` reads only
RustSec ([cargo-deny docs](https://github.com/EmbarkStudios/cargo-deny/blob/main/docs/src/checks/advisories/cfg.md)),
so it would pass `gix` 0.90.0. Adopting `gix` needs an extra advisory feed in
CI.

**libgit2 / `git2`** (C):

| Advisory | Summary | Read-only reach |
|---|---|---|
| [GHSA-27m5-gxxh-x79j](https://github.com/libgit2/libgit2/security/advisories/GHSA-27m5-gxxh-x79j) (CVE-2026-53585), [GHSA-wfx7-g85r-q6vw](https://github.com/libgit2/libgit2/security/advisories/GHSA-wfx7-g85r-q6vw) (2026-07-18) | Unbounded allocation from a delta header (fixed 1.9.5); heap overflow in bundled PCRE reachable via revspec (no patched version listed) | **Yes** |
| [GHSA-54mf-x2rh-hq9v](https://github.com/libgit2/libgit2/security/advisories/GHSA-54mf-x2rh-hq9v), [GHSA-j2v7-4f6v-gpg8](https://github.com/libgit2/libgit2/security/advisories/GHSA-j2v7-4f6v-gpg8) (2024-02-06, [RUSTSEC-2024-0013](https://rustsec.org/advisories/RUSTSEC-2024-0013.html)) | `revparse_single` infinite loop; `index_add` heap corruption | Yes / no |
| [RUSTSEC-2026-0008](https://rustsec.org/advisories/RUSTSEC-2026-0008.html), [-0183](https://rustsec.org/advisories/RUSTSEC-2026-0183.html), [-0184](https://rustsec.org/advisories/RUSTSEC-2026-0184.html) | `git2` wrapper: null pointer to `slice::from_raw_parts` (unsound) | Partly |
| GHSA-cw77 (submodule traversal), CVE-2026-5917 and others | Submodules, SSH/HTTP transports | No |

The 2026 libgit2 CVEs are also absent from RustSec. Licensing: the crates
declare MIT OR Apache-2.0, but the vendored C library is **GPL-2.0 with a
linking exception** ([COPYING](https://github.com/libgit2/libgit2/blob/main/COPYING)).
`cargo deny` reads the declared license and passes it; rule 6 ("no copyleft")
would still be strained.

## 3. Configuration and trust

| | Reads repo-local config | Can it be ignored? |
|---|---|---|
| git CLI | Always `$GIT_DIR/config` plus `include.path`. "Protected configuration" is system, global and command scope; `safe.directory` and similar keys are honored only there ([git-config](https://git-scm.com/docs/git-config#_protected_configuration)) | No, but a `-c` override (command scope) wins over it. `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`. The ownership check runs in repository discovery (`setup.c:1720,1748`) and `enter_repo`, **not** with an explicit `--git-dir`, which is what `git.rs` passes |
| `gix` | Yes. `Options::isolated()` drops env, system/global/user config and includes, but "load only configuration local to the git repository" ([source](https://github.com/GitoxideLabs/gitoxide/blob/main/gix/src/repository/permissions.rs)). Trust is a per-section filter (`Trust::Reduced`) | Not in the `gix` crate. **Yes** with `gix-odb` alone: `gix_odb::at(objects_dir, hash)` takes a path, reads no config, has no refs, and applies no replace refs unless given a replacement list |
| libgit2 | Levels system, XDG, global, local, worktree, app ([config.h](https://github.com/libgit2/libgit2/blob/main/include/git2/config.h)); `GIT_OPT_SET_SEARCH_PATH` can blank the non-local ones, `GIT_OPT_SET_OWNER_VALIDATION` exists | Not the local level |

Local test (git 2.56.1, hostile repo whose config sets `core.fsmonitor`,
`core.hooksPath`, `diff.external`, a `textconv`, a `filter.clean`,
`core.pager`, `core.sshCommand` and an `include.path` that sets
`core.fsmonitor`; every helper only appends to a marker file). Command →
helpers that ran:

| Command | Repo config trusted | With the runner's `-c core.hooksPath=/dev/null -c core.fsmonitor=false` |
|---|---|---|
| `ls-tree -r -z`, `cat-file --batch`, `rev-parse` | none | none |
| `diff-tree -r -p A B` | `core.fsmonitor` (via the include) | none |
| `diff A B` | external diff, clean filter | **external diff, clean filter** (add `--no-ext-diff --no-textconv`: none) |
| `log -p`, `cat-file --textconv` | textconv | **textconv** |
| `status --porcelain` | clean filter, fsmonitor | **clean filter** |

Three more results:

- `status` still ran a `filter.<n>.clean` helper with the runner's flags. The
  helper must be defined in repo config and selected by a worktree
  `.gitattributes`, so it needs a hostile config, but `worktrees/changes.rs:31`
  runs `git status`. Passing `--attr-source=<empty tree>` and
  `-c core.attributesFile=/dev/null` stopped it in the test. A separate fix,
  not part of this design.
- **Replace refs break anchors.** With `refs/replace/<blob id>` planted,
  `git cat-file -p <blob id>` and `cat-file --batch` returned the attacker's
  bytes; `git --no-replace-objects` returned the real blob. `gix` has the same
  switch (`core.useReplaceRefs=false`, which Codex sets).
- **Alternates are honored**: with `objects/info/alternates` planted, `cat-file`
  returned a blob from a foreign repository. Read-only `.git` is the defense;
  no flag disables it.
- A **shim repository** avoids all of it for the CLI: a harness-owned bare repo
  whose only content is `objects/info/alternates` naming the real objects
  directory. Tested with the same hostile repo and a planted replace ref:
  `ls-tree`, `cat-file -p` (returned the real blob), `diff-tree -p` ran no
  helper. Its config is the three default lines `git init --bare` writes.
  (A SHA-256 repository needs a SHA-256 shim.)

## 4. What comparable tools do

Checked in each project's `Cargo.toml` and source on 2026-12-16/17.

| Tool | Git access | Notes |
|---|---|---|
| Zed | git CLI only (no `git2` or `gix` in `crates/git/Cargo.toml`) | `ls-tree`, `cat-file --batch`; `clippy.toml` bans `Command::new` so every call gets `-c core.fsmonitor=false` |
| Codex CLI | git CLI, plus `gix` 0.90.0 (`sha1` only) for an internal baseline repo | `core.fsmonitor=false` override in `git-utils/src/fsmonitor.rs`; baseline opens with `Options::isolated()` and `core.useReplaceRefs=false`, and never follows a gitfile |
| OpenCode | git CLI | `--no-optional-locks -c core.fsmonitor=false` (`plugin/vcs/git.ts`); no `gix`/`git2` in any `Cargo.toml` |
| T3 Code | git CLI (`apps/server/src/git`, `peer/handoff`) | `--no-optional-locks`; no `fsmonitor` or `hooksPath` override found |
| Claude Code | closed source | not verified |
| Jujutsu | `gix` 0.91.0 for objects (`attributes`, `blob-diff`, `index`, `max-performance`, `sha1`, `sha256`), git CLI for remotes ([docs](https://github.com/jj-vcs/jj/blob/main/docs/config.md)) | opens the user's own repo with default permissions and `strict_config` |
| GitButler | `gix` 0.91.0 and a forked `git2` (vendored libgit2, patched in `Cargo.toml`) | |
| cargo | `git2` 0.21.0 (`https`, `ssh`) and `gix` 0.90.0 (`dirwalk`, `status`) | |
| Starship, Helix | `gix` (`status`, `revision`; helix optional `git` feature) | read the user's own repo, prompt/gutter speed |
| gitui | `git2` plus `gix` 0.84.0 | |

Pattern: agent tools that open repositories they do not trust (Zed, Codex,
OpenCode) use the git CLI with an enforced `core.fsmonitor=false`; `gix` is used
where the repository is the user's own, or isolated and internal (Codex).

## 5. Performance (this machine, 12 cores, git 2.56.1)

Mean over a loop of 100–200 calls, `ruvi` (500 files) and this repo (146 files); bash adds a
fork per call, so spawn numbers are upper bounds.

| Operation | Cost |
|---|---|
| `git rev-parse HEAD`, one spawn | 1.0–1.3 ms |
| `git cat-file -p <id>`, one spawn per blob | 1.5–1.6 ms per blob |
| `git ls-tree -r -z HEAD`, one spawn | 2.5–3.1 ms |
| `git diff-tree -r --raw HEAD~20 HEAD` | 3.4–6.2 ms |
| One persistent `cat-file --batch`, 100–500 blobs | 51–75 µs per blob (all 500 blobs of `ruvi`: 35 ms) |
| Same, inside `bwrap --unshare-all`, `.git` read-only, no home, no network | 42 ms for 500 blobs; spawn of the confined process 4.0 ms vs 1.1 ms plain |

Reading: a cold index of a 500-file repository costs ~40 ms of git time; a
per-call spawn design would cost 1000 spawns/s ≈ 1.0–1.6 cores for 1000 reads/s,
which one persistent process per repository avoids. Worktrees of one repository
share one object store, so 100 agents need one batch process per repository,
and a blob-id cache means only changed blobs are read. In-process `gix` speed
was **not** measured: it needs `cargo fetch` (rule 1, Rue's go-ahead).

## 6. `gix` maturity and footprint

- Releases ([crates.io](https://crates.io/crates/gix)): 0.81 (2026-03-22) to
  0.91.0 (2026-11-22): ten breaking `0.x` releases in eight months; 0.82 was
  yanked. License MIT OR Apache-2.0 (on the allow list). 63 M downloads.
- MSRV: 0.90.0 needs 1.88 and fits our `rust-version = "1.89"` but is inside
  GHSA-4c7q's range; 0.91.0 needs **1.95**, which fits only if §1's raise to
  1.98 is approved.
- Footprint, derived from crates.io metadata for Linux (same method as design
  §7, `cargo tree` gives the exact tree): `gix` 0.90.0 with
  `default-features = false, features = ["sha1"]` is **88 crates** (39
  `gix-*`); with `blob-diff` (needed for `diff_tree_to_tree`) **105**; `gix-odb`
  alone **54** (18 `gix-*`). `Cargo.lock` has 151 crates today. `git2` 0.21.0
  without `https`/`ssh` is 12 crates plus a vendored libgit2 compiled with `cc`.
- Coverage: tree traversal (`Tree::traverse`, `lookup_entry`), blob read, and
  `status` exist. Tree diff is behind `blob-diff`; the cartography does not need
  it, since two trees compare as `path → blob id` maps.

## 7. Where git runs

A confined git helper costs one ~3 ms extra spawn per helper lifetime, not per
call (§5), and `cat-file --batch` works with only the git directory mounted
read-only. `ruvi-harness-sandbox` already provides
the confinement (`sandbox-exec`: read/write/execute allowlists, rlimits, no
network). `gix` in-process would put hostile-pack parsing, with the DoS
advisories above, in the Zone B daemon; `gix` in a helper is the same
confinement the parser used to need.
