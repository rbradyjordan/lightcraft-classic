# lcc-generate

The diffusion fill for LightCraft Classic's Remove tool on macOS: the command-line tool (`sd-cli`) of
[stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp), built unchanged and shipped as
`Contents/MacOS/lcc-generate` next to `lcc-remove`. Generative Remove's diffusion tier
(`crates/engine/src/classic_remove_rorem.rs`) runs it per fill; the fast LaMa fill stays on `lcc-remove` (see
`../remove/README.md`). `LIGHTCRAFT_GENERATE_HELPER=<path>` points the engine at another build.

- **Pinned source:** commit `999f489f3aca9cbe9f6ce93fa8cb9769a526c3be` (release `master-1243-999f489`), with its
  submodules (ggml among them). `build-sd.sh` holds the pin and refuses any other commit, a different ggml, or
  local changes.
- **Build:** `packaging/macos/classic.sh` calls `build-sd.sh target/lcc-generate`, copies the binary into the app,
  copies `licenses/` to `Contents/Resources/Licenses/stable-diffusion.cpp/`, and ad-hoc signs `lcc-generate`
  before the app's own signature. The script configures with
  `cmake -B <build> -DCMAKE_BUILD_TYPE=Release -DSD_METAL=ON -DSD_OPENSSL=OFF -DSD_WEBP=OFF -DSD_WEBM=OFF -DGGML_METAL_EMBED_LIBRARY=ON`
  and builds with `cmake --build <build> -j 6 --target sd-cli` (`SD_CPP_JOBS` changes the 6): Metal with its shaders inside the binary, no
  OpenSSL (the app only gives it local files), no WebP or WebM. The result links only macOS system libraries
  and frameworks (Metal, MetalKit, Accelerate, Foundation). It needs git, CMake and Xcode's command-line tools.
- **Cache:** the source is cloned once into `target/sdcpp-src` (shallow, `--recursive`) and built in
  `target/sdcpp-build/<commit>`. Paths are resolved, so a `git archive` copy whose `target/` links to the
  repository's `target/` reuses the same checkout and build. A finished `target/lcc-generate/sd-cli` that reports
  the pinned commit (`--version`) is not rebuilt.
- **Overrides:** `SD_CPP_SRC=<checkout>` builds from an existing checkout of the pinned commit instead; it is only
  read, never fetched, checked out or written to. (Upstream's CMake configure runs `git describe --dirty` in it to
  stamp the version, which briefly takes git's index lock and may refresh the index's stat cache; no tracked file
  changes.) `SD_CPP_BUILD=<dir>` picks the CMake build folder (outside the source).

## Licence

stable-diffusion.cpp and ggml are MIT. The other code compiled into `sd-cli` with these options is oniguruma
(BSD-2-Clause), utf8proc (MIT), darts-clone (BSD-2-Clause), JSON for Modern C++ (MIT), cpp-httplib (MIT), miniz
(MIT), zip (licence notice in its header) and stb (MIT or public domain). `build-sd.sh` copies their licence files
from the pinned source into `licenses/`, and cuts the licences that live inside source files into
`licenses/THIRD-PARTY-NOTICES.txt`; the app carries the folder in `Contents/Resources/Licenses/stable-diffusion.cpp/`.

## Model pack

No model ships with the app. `lcc-generate` pairs with the "generate" model pack in
`crates/engine/src/classic_models.rs` (Generative Remove (RORem)): the RORem-mixed UNet (GGUF, q4_K) with the SDXL inpainting VAE and its two
text encoders, about 3.8 GB, downloaded on request. Those weights carry their own licences (RORem: Apache-2.0;
SDXL Inpainting 0.1: CreativeML Open RAIL++-M, whose use restrictions pass on to users), which the pack
download shows; they are not part of this build.

Check it by hand:

```sh
packaging/macos/generate/build-sd.sh /tmp/lcc-generate        # fetches and builds once, then reuses
/tmp/lcc-generate/sd-cli --version                            # stable-diffusion.cpp version master-1243-999f489, commit 999f489
otool -L /tmp/lcc-generate/sd-cli                             # system libraries only
```
