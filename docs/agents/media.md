# Pictures, videos and sounds

Paths are in `crates/ferry-core/src`. The root `AGENTS.md` applies here too.

- **Pictures** are converted by `files/convert.rs`: new files beside the old,
  through `Device`, their colour profile copied and their EXIF kept, or its place
  or all of it left out (`photo::Carried`). Never drop the profile silently. A
  HEIC's own details come from `preview/heif.rs`.
- **Videos and sounds** are converted by `files/convert/media.rs`, with ffmpeg's
  libraries alone (`ffmpeg/libav/make.rs`, feature `libav`): into the temporary
  folder, then beside the original with `Device::write_from`. Streams are copied
  where the new type takes them. H.264 comes from the computer's own encoder
  (`H264` there, the first that opens), as x264 is GPL. HDR is refused for it, and
  interlaced video stays interlaced: the libraries have no filters. Codec numbers
  can differ between ffmpeg's versions (HEVC's does): go by name.
- **ffmpeg** (`preview/media/ffmpeg.rs`) plays and decodes what the app can't itself.
  - It's an LGPL build in `libs/ffmpeg` (`scripts/ferry.sh libs` or `ferry.ps1`:
    BtbN's for Linux and Windows, built from source for macOS and carried in
    `Contents/Frameworks`), else one on the PATH. Never link it in or bundle a
    GPL build. `ffmpeg::available()` says whether there is one.
  - A phone's or server's file reaches the ffmpeg program through a server on
    127.0.0.1 (`ffmpeg/serve.rs`): a random token per file, the bytes read with
    `Device::read_range`.
  - With the `libav` feature (on in ferry-ui), ffmpeg's libraries do the
    player's probe, frames, sound and seek-bar pictures, subtitles inside a
    video and HEIF photos (`thumbs::heif_still`) in the app (`ffmpeg/libav.rs`,
    loaded with libloading, hand-written bindings), reading a phone's file
    through `serve`'s pieces without HTTP. Without the libraries, the program
    runs instead.
  - The bindings cover ffmpeg 9 (libavformat 63, libavcodec 63, libavutil 61,
    libswscale 10, libswresample 7) and ffmpeg 8 (62, 62, 60, 9, 6), which share
    offsets and functions; other versions aren't used. Adding one means checking
    every offset, constant and function with `ffmpeg/libav_offsets.c`.
  - A file stays open between uses for up to 5 s, and the player lets go of it
    as it closes (`decode::let_go`): Windows can't delete a file held open.
