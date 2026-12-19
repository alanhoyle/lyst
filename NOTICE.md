# Third-party notices

lyst is under the [MIT license](LICENSE). Its binaries also contain a library
under a license that asks for its source to be pointed out. lyst uses it
unchanged, as published on crates.io. The exact versions of everything are in
[Cargo.lock](https://github.com/alanhoyle/lyst/blob/main/Cargo.lock).

- **Symphonia** (`symphonia` and the `symphonia-*` crates, 0.5.5), which decodes
  audio, is under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/).
  Source: <https://crates.io/crates/symphonia/0.5.5> and
  <https://github.com/pdeljanov/Symphonia>

To build lyst with a changed copy of it, get
[lyst's source](https://github.com/alanhoyle/lyst), point Cargo at your copy
with a
[`[patch.crates-io]`](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html)
section in `Cargo.toml`, and run `cargo build --release`.
