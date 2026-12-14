# lcc-remove

The Remove tool's model helper for LightCraft Classic on macOS. It runs a Core ML inpainting model (the LaMa
eraser today) for `crates/engine/src/classic_remove_helper.rs`. One Swift file, built with `swiftc` by
`packaging/macos/classic.sh` and ad-hoc signed into `Contents/MacOS/` next to `lcc-vision`. It uses no Xcode
project and no third-party packages.

- **Protocol:** described at the top of `lcc-remove.swift`. The Rust half is `encode_request`, `read_frame` and
  `decode_event` in the engine module.
- **Lifecycle:** the engine starts it on first use with `--serve --cache <dir> --idle-minutes 5` and keeps it
  running. It quits on `Quit`, when stdin closes, or after the idle time.
- **Models:** none ship with the app. The helper loads the path it is given: a `.mlpackage` or `.mlmodel` is
  compiled once into the cache folder and reused while the copy is newer than the source; a `.mlmodelc` is
  loaded as it is. The input and output names are read from the model's description at load, and the `Ready`
  event reports what was found.
- **Without a model:** `builtin:echo` (and `builtin:slow-echo`, one second per seed) are test engines that fill
  the hole with the mean colour of the rest of the picture.

Check it by hand:

```sh
swiftc -O packaging/macos/remove/lcc-remove.swift -o /tmp/lcc-remove
/tmp/lcc-remove --selftest                                   # codec and test engine, no model needed
/tmp/lcc-remove --describe <LaMa.mlpackage> --cache /tmp/lcc-remove-cache   # what a model takes and gives
LIGHTCRAFT_REMOVE_HELPER=/tmp/lcc-remove lightcraft-cli ...  # use this build instead of the bundled one
```
