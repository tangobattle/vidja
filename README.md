# vidja

Frames and sound in, an MP4 out, coded by the platform's own codecs.

| Where | Picture (H.264) | Sound (AAC) |
|---|---|---|
| macOS, iOS | VideoToolbox | AudioToolbox |
| Windows, x64 and arm64 | Media Foundation | Media Foundation |
| Android | MediaCodec | MediaCodec |
| A browser | WebCodecs | WebCodecs (Opus where it has no AAC) |
| Linux | ffmpeg, run as a child | ffmpeg |

Only Linux needs anything installed or bundled: an `ffmpeg` with libx264,
beside the program or on the path.

The platform's part is the codecs and nothing more. The color conversion,
the resampling and the MP4 are Rust, the same everywhere: every platform's
codecs are given the same NV12 and the same 48 kHz samples. The MP4 is
written as it is made, isn't fragmented, and has its index first.

The browser's part needs WebCodecs' unstable bindings
(`--cfg=web_sys_unstable_apis`) and a page with shared memory; the host says
how it starts a worker (`vidja::Spawn`).

Shared by [Tango](https://github.com/tangobattle/tango) and
[Nettai](https://github.com/nettaisen/nettai), where it comes from.

## Tests

```sh
cargo test                  # the platform's codecs make the MP4 asked for
cargo test -- --ignored     # and it plays as it was given (needs ffmpeg)
```
