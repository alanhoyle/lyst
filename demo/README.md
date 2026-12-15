# The demo

`lyst.gif`, shown at the top of the [README](../README.md), is recorded with
[VHS](https://github.com/charmbracelet/vhs) from [demo.tape](demo.tape). To
record it again, build a release and run VHS from the repository's top folder:

```shell
cargo build --release
vhs demo/demo.tape
```
