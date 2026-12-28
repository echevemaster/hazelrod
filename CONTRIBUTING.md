# Contributing

Bug reports, ideas and pull requests are welcome.

- **Something fails:** open a [bug report](https://github.com/echevemaster/hazelrod/issues/new?template=bug.yml).
- **A larger change:** open a [proposal](https://github.com/echevemaster/hazelrod/issues/new?template=proposal.yml)
  first, so that nobody works on something that does not fit.
- **A security problem:** follow [SECURITY.md](SECURITY.md) instead of opening an issue.

## Making a change

You need Rust 1.88 or newer, and Docker for the tests that use the real services.

1. Read [docs/architecture.md](docs/architecture.md). `crates/core` defines the
   ports and never depends on a provider.
2. Add a test that fails without your change.
3. Run the checks that CI runs:

   ```bash
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

   The tests that need Manticore and the models are described under
   "Development" in the [README](README.md#development).
4. Update the documentation when you change an option, a command or the API.
5. Open a pull request against `main`. Commit messages follow
   [Conventional Commits](https://www.conventionalcommits.org), for example
   `fix: keep facets of empty lists`.

If your change affects the order of the results, include the output of
`hazelrod eval` before and after. The sample catalog in `examples` is enough to
start; [examples/esci](examples/esci/README.md) gives more reliable numbers.

Contributions are accepted under the [Apache-2.0](LICENSE) license.
