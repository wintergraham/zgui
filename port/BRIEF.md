# Porting Ask's zgx fork to upstream v0.4.1

`ask/zgx-0.4.1-wip` is Ask's pin (`9b86e943`) merged with upstream `v0.4.1` (merge base `d919995ea`), committed with the
conflicts still in it: 1,015 conflicts in 132 files, zdiff3 markers (ours, base, upstream's). About 335 commits are ours
alone (`port/fork-commits.txt`). Nobody ships this branch; the finished tree is recorded as one merge of the two parents.

## Goal

Upstream's 0.4.1 with everything Ask relies on still working. No behaviour of ours disappears by accident, and
no upstream fix is lost by accident.

## Resolving

- Work in your own branch `port/<area>` from `ask/zgx-0.4.1-wip`, in your own worktree. `python3 port/assign.py <area>`
  lists your files. Edit only those. Another area's file needs a change: write it in your ledger under "Needs from
  others" with the exact signature or line.
- For each conflict, find out why our side exists before choosing: `git log -L` or
  `git log d919995ea..9b86e943 -- <file>`, and the same for upstream with `git log d919995ea..v0.4.1 -- <file>`.
- Upstream did the same thing as us: take upstream's and drop ours, once you've seen that it covers our case (our tests
  for it still apply). Different things: keep both. Upstream restructured the code: carry our behaviour into the new
  structure; don't bring the old structure back.
- Where both can't be kept, keep Ask's behaviour if an Ask commit names a bug a person hit, otherwise upstream's. Write
  down every such choice.
- A deleted file we had patched (`zgx-gpu/src/{text,prepared,font_cache}.rs`): find each of our patches' new home
  (often `crates/zgx-text`), port it or show it isn't needed, then delete the file.
- Text that merged without a conflict can still be wrong: read the auto-merged parts of your files that touch what
  both sides changed (`git diff 9b86e943 -- <file>` and `git diff v0.4.1 -- <file>`), and look for duplicated items.
- Keep our tests and upstream's. A test of ours whose expectation upstream deliberately changed gets the new one, with the
  reason in the ledger. Never weaken a tolerance or delete a test to get a pass.
- `zgx.d.luau` is generated from `zgx.d.luau.in` (`ZGX_BLESS=1 cargo test -p zgx-script --test tooling types::`).
  Resolve the `.in` file; the other is regenerated once the crate compiles.
- `origin/ask/upstream-sync` is an older finished merge of upstream up to 0.1.10. Its resolutions are a useful
  reference (`git show origin/ask/upstream-sync:<file>`), but it lacks 291 of our later commits: never copy a file from it.
- Mechanical scripts are fine for reading and listing. Don't resolve by a blanket "ours" or "theirs".

## The ledger

`port/ledger/<area>.md`, committed with your work:

1. **Kept**: every fork commit that touches your files (a line each: hash, what it does, where it lives now, or
   "upstream has it: <where>", or "dropped: <why>"). None missing. This becomes the regression list.
2. **Choices**: conflicts where one side lost something.
3. **Needs from others**: changes outside your files.
4. **To test**: what a person would see in Ask if you got it wrong, one line each, most likely first.
5. **Unsure**: anything you couldn't settle, with file and line.

## Rules

- No conflict markers left in your files (`git grep -nE '^(<{7}|={7}$|>{7}|\|{7})' -- <files>`), and each Rust file passes
  `rustfmt --check --edition 2024` as far as parsing goes. The workspace won't compile until every area is in, so don't
  run cargo in this stage.
- Commit as you go, push `port/<area>` to `origin` (wintergraham/zgui) only. Never push to or open anything on `upstream` (zeronsh/zgx).
- Commit messages end with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`.
- Don't touch other worktrees, uncommitted work, other threads, or Ask's own `canary`. Delete only what you made.
