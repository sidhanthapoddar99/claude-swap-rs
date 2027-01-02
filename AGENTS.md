# cswap

cswap is one Rust program: a command line and a dashboard in the terminal that manage accounts of coding agents. `integrations/herdr/` holds its layout and mods for herdr, in JavaScript. `build.rs` puts them into the program, so an edit there changes the program too.

## Check your work

Every test, lint and format check runs through [fastgate](https://github.com/sidhanthapoddar99/fastgate), here and in CI. The checks stand in `.fastgate/boundaries/`. Do not run `cargo test`, `cargo clippy` or `node --test` by hand: fastgate reuses what a change cannot affect and shares the computer with other runs.

```bash
fastgate run rust.unit --filter NAME    # one test, while you work
fastgate run --only tests --delta main  # the tests your branch reaches
fastgate run --delta main               # before you hand over: lint, format and tests of the branch
fastgate run                            # everything
cargo fmt                               # fixes the format; fastgate only reports it
```

- `herdr.mods` starts each herdr mod once with `herdr-app check`, so it needs herdr-app on this computer. CI has none and skips it, so run it here after an edit to a mod.
- The checks marked `when: asked` start the built program and read `install.ps1`. CI asks for them on macOS and Windows.
- Add a test beside the code it tests: Rust in `src/` or `tests/cli.rs`, the mods in `integrations/herdr/test/`.

## Rules

- A test never touches a real account. Use `Sandbox` (`src/testutil.rs`) or `Env` (`tests/cli.rs`): a made-up home, stand-in agents, no network. Stop every process that a test starts.
- Never put a real name, email address, account or token in code, tests or docs. This repository is public.
- Work on a branch in a worktree, `.worktrees/<name>`. Land it with `fastgate merge <branch>`: it merges into the local `main` once the merged result passes every check, and never pushes.
- Add a line under `## [Unreleased]` in `CHANGELOG.md` for a change that a user sees.
- Raise the version only for a release, in `Cargo.toml`, `Cargo.lock` and `integrations/herdr/manifest.json` together. A pushed tag `v<version>` on `main` builds and publishes the release.
- A new file in `integrations/herdr/` also goes into its `manifest.json`. `integrations/herdr/RECIPE.md` says how the layout works and why.
