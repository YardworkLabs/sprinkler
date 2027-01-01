# Contributor guide for sprinkler

This file is for everyone who changes this repository. It states how the project is built and reviewed. Reviews apply these rules, so read it before the first edit.

## Repository map

Rust 2024 Cargo workspace. Sprinkler holds the unofficial console targets of the Backyard engine. The engine is the private submodule `engine/`. Its crates are named `ember-*` and its CLI is `ember`.

| Path | Role |
| --- | --- |
| `targets/<console>/` | `target.toml`, the launcher `ember-target-<console>`, and the shell crate with its C `shim/`. `targets/gamecube/` has no shell and reuses `ember-wii`. |
| `tools/<console>/` | Build scripts, patches for `std` and `libc`, target specs, shader scripts. |
| `tools/consoles.sh` | Shared shell code: the pinned nightly, the `rust-src` check, the feature filter. |
| `crates/ember-target-console` | The launcher program and the per-console requirement checks. |
| `crates/ember-host` | Runtime shared by every shell: assets, saves, audio mixer, pads, frame timing. |
| `crates/ember-quad2d`, `crates/ember-mesh3d` | The 2D and 3D draw lists for shells without wgpu. |
| `crates/ember-3ds-texture` | The 3DS texture format and cooker. |
| `crates/ember-wasm2c`, `crates/ember-wasm2c-gen` | Wii U script imports and their generator. |
| `tools/nds`, `crates/ember-nds-net` | The experimental DS host in C and its network client. The crate is its own workspace with its own `Cargo.lock`. |
| `engine/` | Pinned engine submodule. Read-only here. |
| `docs/` | Human docs. [`docs/README.md`](docs/README.md) is the index. |

Console names for scopes: `3ds`, `psp`, `vita`, `wii`, `gamecube`, `wiiu`, `switch`, `nds`.

## Workflow

- `main` is the only long-lived branch. Base every branch on it.
- Branch names: `feat/<slug>`, `fix/<slug>`, `perf/<slug>`, `refactor/<slug>`, `test/<slug>`, `docs/<slug>`, `ci/<slug>`, `chore/<slug>`.
- Pull requests target `main` and are squash-merged. The PR title becomes the commit message, so write it as a Conventional Commit.
- PR description: a short summary of what and why. No checklists, no test plan sections, no tool attribution, no `Co-Authored-By` or "Generated with" lines.
- Keep each PR to one change. Do not bundle refactors, reformatting, or unrelated fixes with a feature.
- Never pass `--no-verify`. Fix the failing hook.

### Commit messages

Conventional Commits, one line, no body:

```text
feat(switch): save frame dumps next to the pipeline cache
fix(wiiu): free the content buffer after the bundle is written
docs(vita): describe the shader check
chore(engine): bump the engine pin
```

- Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, `chore`.
- Scope is a console name or a crate name: `3ds`, `psp`, `vita`, `wii`, `gamecube`, `wiiu`, `switch`, `nds`, `target-console`, `host`, `quad2d`, `mesh3d`, `wasm2c`, `engine`. Cross-cutting commits may omit it.
- Start with a lowercase verb. Describe the change itself.

## Checks before you push

Run these from the repository root. They need the `engine/` submodule and no console SDK.

```sh
cargo fmt --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --locked -p ember-wasm2c-gen -- --check
```

Never run `cargo fmt --all`. It formats the engine submodule.

Then run test and clippy for each shell with its features:

| Crate | Features |
| --- | --- |
| `ember-3ds` | `render3d,box3d,replay` |
| `ember-vita` | `render3d,box3d` |
| `ember-psp` | `render3d,box3d` |
| `ember-wii` | `render3d,box3d` |
| `ember-wiiu` | `render3d` |

`ember-wiiu` also has `box3d`, and `ember-switch` has features of its own. CI turns them on only in the console builds. [Development](docs/development.md#ci) lists those feature sets.

```sh
cargo test --locked -p ember-3ds --features render3d,box3d,replay
cargo clippy --locked -p ember-3ds --all-targets --features render3d,box3d,replay -- -D warnings
```

When you change `crates/ember-nds-net`, also run:

```sh
cargo fmt --check --manifest-path crates/ember-nds-net/Cargo.toml
cargo test --manifest-path crates/ember-nds-net/Cargo.toml --locked --features host
cargo clippy --manifest-path crates/ember-nds-net/Cargo.toml --locked --all-targets --features host -- -D warnings
```

When you change shader sources, also run:

```sh
tools/vita/shaders.sh --check
tools/wiiu/shaders.sh --check
```

Code behind a console `cfg` only compiles in a console build. If you cannot build for that console, say so in the PR.

## Code rules

- Write the minimum code that solves the problem. No speculative abstractions, no features nobody asked for, no configuration for hypothetical needs.
- Surgical diffs. Touch only what the task requires. No drive-by reformatting, renames, or "improvements".
- Read the neighboring code first and match it. Rust looks like Rust, shell looks like the scripts beside it, C matches the shim it joins.
- Add no comments, in Rust, C, shell or any other code. Let names and small functions carry the meaning, and put the reasoning in the PR description. The only comments allowed are:
  - `// SAFETY:` comments, which every `unsafe` block needs.
  - Tool directives such as `rustfmt::skip`, license headers and generated-file markers.
  - Doc comments that a tool reads.
- No defensive layers around things that cannot fail. Let errors propagate unless there is a real recovery path.
- No dead code and no `TODO: implement` placeholders.
- Keep behavior that more than one console needs in the shared crates, not in a shell.
- Do not name a game or a project in code, docs, tests, or commit messages.
- Shell scripts use `set -euo pipefail`, quote expansions, and stop with a message that says what is missing and how to fix it.
- Never edit generated files by hand: `crates/ember-wasm2c/src/imports.g.rs`, the `.gxp` files in `targets/vita/shim`, and `targets/wiiu/shim/render3d.gsh`.
- If a requirement is ambiguous, state your interpretation in the PR or ask.

## Engine boundary

- `engine/` is read-only. Never edit files under it or patch around it here.
- A change the engine needs goes to the engine repository first.
- Bump the `engine/` pin in its own PR. See [Development](docs/development.md#the-engine-pin).
- The engine is private, so only maintainers can build here. Pull requests from forks get the PR title, format, and shader checks. A maintainer runs CI for that commit from a branch in this repository before merge. See [Development](docs/development.md#ci).

## Tests

- Tests are fast, host-only, and live in `#[cfg(test)]` modules or in a crate's `tests/` folder.
- Fixtures are synthetic. Build them in memory or in a temporary folder.
- Never commit console SDK files, keys, firmware, or copyrighted assets, and never require them for a test to pass.
- Test behavior, boundaries, and error paths. Never delete or skip a test to make it pass.

## Documentation

- Update `docs/` in the same PR as the behavior it describes: flags, environment variables, defaults, paths, and requirements.
- Every docs folder has an index. Add new pages to `docs/README.md`.
- Describe the present. Keep version notes, dates, and "previously" out of pages.
- Style: short sentences, simple words, present tense, imperative where it instructs. No hype words, no emoji. No em dashes or en dashes; use periods, commas, or parentheses.
- Keep the README compact. Details belong in `docs/`.
