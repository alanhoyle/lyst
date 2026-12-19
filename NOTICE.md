# Third-party notices

lyst is under the [MIT license](LICENSE). Its binaries also contain libraries
under licenses that ask for their source to be pointed out. lyst uses each of
them unchanged, as published on crates.io. The exact versions are in
[Cargo.lock](https://github.com/alanhoyle/lyst/blob/main/Cargo.lock).

- **Symphonia** (`symphonia` and the `symphonia-*` crates, 0.5.5), which decodes
  audio, is under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/).
  Source: <https://crates.io/crates/symphonia/0.5.5> and
  <https://github.com/pdeljanov/Symphonia>
- **ansi_colours** (1.2.3), which matches colors to a terminal's palette, is
  under the
  [GNU Lesser General Public License 3.0](https://www.gnu.org/licenses/lgpl-3.0.html)
  or later. Source: <https://crates.io/crates/ansi_colours/1.2.3> and
  <https://github.com/mina86/ansi_colours>

To build lyst with a changed copy of either, get
[lyst's source](https://github.com/alanhoyle/lyst), point Cargo at your copy
with a
[`[patch.crates-io]`](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html)
section in `Cargo.toml`, and run `cargo build --release`.
