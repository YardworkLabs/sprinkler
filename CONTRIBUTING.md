# Contributing to sprinkler

Bug reports, console fixes, documentation fixes, and new console support are welcome. This page covers the basics. The code and review rules are in [AGENTS.md](AGENTS.md).

## Know the limits first

Sprinkler builds against the Backyard engine, a private repository. Only maintainers can build the consoles. You can still read the code, report problems, and send a pull request. A pull request from a fork gets the PR title, format, and shader checks. Before merge, a maintainer runs CI for that commit from a branch in this repository.

## Where a change belongs

| The change | Send it to |
|---|---|
| A console shell, launcher, build script, or console doc | This repository |
| Behavior that several consoles share | The shared crates in this repository |
| A change to the engine, its ABI, or its CLI | The engine repository |
| A bump of the `engine/` pin | This repository, in a pull request of its own |

Do not patch the engine from here. If a console needs an engine change, make that change in the engine first.

## Report a bug

Open a [bug report](https://github.com/YardworkLabs/sprinkler/issues/new?template=bug_report.yml). Name the console, the build script or `ember package` command, and the error text. Do not attach keys, firmware, or copyrighted files. Describe them instead.

## Ask for a console or a feature

Open a [feature request](https://github.com/YardworkLabs/sprinkler/issues/new?template=feature_request.yml). For a new console, say which toolchain and homebrew SDK it uses and what an emulator or a device can run. A new console is a large change, so agree on the plan in an issue before you write code.

## Make a change

1. Fork the repository and branch from `main`.
2. Name the branch after the change type: `feat/<slug>`, `fix/<slug>`, `perf/<slug>`, `refactor/<slug>`, `test/<slug>`, `docs/<slug>`, `ci/<slug>`, or `chore/<slug>`.
3. Keep the pull request to one change.
4. Match the surrounding code.
5. Add or update tests for the behavior you changed. Do not commit console SDK files, keys, firmware, or copyrighted assets.
6. Update `docs/` in the same pull request when you change a flag, a variable, a default, a path, or a requirement.
7. Open the pull request against `main`.

## Run the checks locally

The host checks need the `engine/` submodule and no console SDK. The full list, with the per-console feature runs, is in [AGENTS.md](AGENTS.md#checks-before-you-push) and [Development](docs/development.md#host-checks). The core set:

```sh
cargo fmt --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --locked -p ember-wasm2c-gen -- --check
```

Use `cargo fmt --check`, never `cargo fmt --all`, which also formats the engine.

CI runs these checks, plus a shell build for each console, on pull requests from branches in this repository. Fork pull requests get no deploy keys, so `Cargo check`, `Cargo test`, and `Cargo clippy` are skipped and the console checks stay pending. [Development](docs/development.md#ci) lists every job. Say in the pull request which console builds you ran, if any.

## Commit messages and PR titles

Pull requests are squash-merged. The PR title becomes the commit message. Write commit subjects and the PR title as one-line [Conventional Commits](https://www.conventionalcommits.org/):

```text
feat(switch): save frame dumps next to the pipeline cache
fix(wiiu): free the content buffer after the bundle is written
docs(vita): describe the shader check
```

- Use a type from `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, or `chore`.
- Use a console name or a crate name as the scope, for example `switch` or `host`.
- Start with a lowercase verb. Write one line and no body.
- Describe what changed and why in the PR description, in a few sentences. No checklists.

## License

By contributing, you agree that your work is licensed under the [MIT license](LICENSE).
