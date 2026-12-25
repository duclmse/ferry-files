/* The offsets and numbers libav.rs uses, printed from ffmpeg's headers: check them against
 * `libav.rs`'s `off` module and constants when moving to another ffmpeg. Build it with the
 * headers of the ffmpeg in libs/ffmpeg (the release's `include` folder), for example:
 *   cc -I path/to/include libav_offsets.c -o offsets && ./offsets
 * (on Windows, `cl /I path\to\include libav_offsets.c`). It links nothing. */
#include <stddef.h>
#include <stdio.h>
#include <libavformat/avformat.h>
#include <libavcodec/avcodec.h>
#include <libavutil/frame.h>
#include <libavutil/channel_layout.h>
#include <libavutil/error.h>
#include <libswscale/swscale.h>
#include <libswresample/swresample.h>
#define O(T, f) printf("%s.%s %zu\n", #T, #f, offsetof(T, f));
#define V(x) printf("%s %lld\n", #x, (long long)(x));
int main(void) {
  O(AVFormatContext, pb) O(AVFormatContext, nb_streams) O(AVFormatContext, streams)
  O(AVFormatContext, start_time) O(AVFormatContext, duration)
  O(AVStream, index) O(AVStream, codecpar) O(AVStream, time_base) O(AVStream, start_time)
  O(AVStream, duration) O(AVStream, disposition) O(AVStream, discard) O(AVStream, metadata)
  O(AVCodecParameters, codec_type) O(AVCodecParameters, codec_id) O(AVCodecParameters, format)
  O(AVCodecParameters, profile) O(AVCodecParameters, level) O(AVCodecParameters, width)
  O(AVCodecParameters, height) O(AVCodecParameters, sample_rate) O(AVCodecParameters, ch_layout)
  O(AVPacket, pts) O(AVPacket, dts) O(AVPacket, stream_index) O(AVPacket, flags)
  O(AVPacket, duration) O(AVPacket, data) O(AVPacket, size)
  O(AVCodecParameters, coded_side_data) O(AVCodecParameters, nb_coded_side_data)
  O(AVPacketSideData, data) O(AVPacketSideData, size) O(AVPacketSideData, type)
  printf("sizeof.AVPacketSideData %zu\n", sizeof(AVPacketSideData));
  O(AVFormatContext, nb_stream_groups) O(AVFormatContext, stream_groups)
  O(AVStreamGroup, index) O(AVStreamGroup, type) O(AVStreamGroup, params) O(AVStreamGroup, disposition)
  O(AVStreamGroup, nb_streams) O(AVStreamGroup, streams)
  O(AVStreamGroupTileGrid, nb_tiles) O(AVStreamGroupTileGrid, coded_width)
  O(AVStreamGroupTileGrid, coded_height) O(AVStreamGroupTileGrid, offsets)
  O(AVStreamGroupTileGrid, background) O(AVStreamGroupTileGrid, horizontal_offset)
  O(AVStreamGroupTileGrid, vertical_offset) O(AVStreamGroupTileGrid, width)
  O(AVStreamGroupTileGrid, height) O(AVStreamGroupTileGrid, coded_side_data)
  O(AVStreamGroupTileGrid, nb_coded_side_data)
  printf("sizeof.tile_grid.offsets %zu\n", sizeof(*((AVStreamGroupTileGrid *)0)->offsets));
  O(AVSubtitle, format) O(AVSubtitle, start_display_time) O(AVSubtitle, end_display_time)
  O(AVSubtitle, num_rects) O(AVSubtitle, rects) O(AVSubtitle, pts)
  printf("sizeof.AVSubtitle %zu\n", sizeof(AVSubtitle));
  O(AVSubtitleRect, type) O(AVSubtitleRect, text) O(AVSubtitleRect, ass)
  O(AVFrame, data) O(AVFrame, linesize) O(AVFrame, extended_data) O(AVFrame, width)
  O(AVFrame, height) O(AVFrame, nb_samples) O(AVFrame, format) O(AVFrame, pts)
  O(AVFrame, best_effort_timestamp) O(AVFrame, sample_rate) O(AVFrame, ch_layout) O(AVFrame, flags)
  O(AVIOContext, buffer)
  O(AVDictionaryEntry, key) O(AVDictionaryEntry, value)
  printf("sizeof.AVChannelLayout %zu\n", sizeof(AVChannelLayout));
  V(LIBAVFORMAT_VERSION_MAJOR) V(LIBAVCODEC_VERSION_MAJOR) V(LIBAVUTIL_VERSION_MAJOR)
  V(LIBSWSCALE_VERSION_MAJOR) V(LIBSWRESAMPLE_VERSION_MAJOR)
  V(AV_PIX_FMT_BGRA) V(AV_PIX_FMT_RGBA) V(AV_SAMPLE_FMT_S16) V(AVMEDIA_TYPE_VIDEO) V(AVMEDIA_TYPE_AUDIO)
  V(AVMEDIA_TYPE_SUBTITLE) V(AV_DISPOSITION_DEFAULT) V(AV_DISPOSITION_ATTACHED_PIC)
  V(AVERROR_EOF) V(AVERROR(EAGAIN)) V(AVSEEK_SIZE) V(AVSEEK_FORCE) V(AV_NOPTS_VALUE)
  V(SWS_BILINEAR) V(SWS_FAST_BILINEAR) V(AVDISCARD_ALL) V(AVDISCARD_DEFAULT) V(AVDISCARD_NONKEY) V(AV_TIME_BASE)
  V(AV_PKT_FLAG_KEY) V(AV_FRAME_FLAG_KEY) V(AVSEEK_FLAG_BACKWARD) V(AV_CODEC_ID_NONE)
  V(AV_STREAM_GROUP_PARAMS_TILE_GRID) V(AV_PKT_DATA_DISPLAYMATRIX) V(SUBTITLE_TEXT) V(SUBTITLE_ASS)
  /* Writing files (libav/make.rs). */
  O(AVFormatContext, oformat) O(AVFormatContext, nb_chapters) O(AVFormatContext, chapters)
  O(AVFormatContext, metadata) O(AVFormatContext, bit_rate)
  O(AVStream, avg_frame_rate) O(AVStream, sample_aspect_ratio)
  O(AVCodecParameters, codec_tag) O(AVCodecParameters, bit_rate)
  O(AVCodecParameters, bits_per_coded_sample) O(AVCodecParameters, bits_per_raw_sample)
  O(AVCodecParameters, sample_aspect_ratio) O(AVCodecParameters, framerate)
  O(AVCodecParameters, color_range) O(AVCodecParameters, color_primaries)
  O(AVCodecParameters, color_trc) O(AVCodecParameters, color_space)
  O(AVCodecParameters, chroma_location) O(AVCodecParameters, frame_size)
  O(AVCodecContext, time_base) O(AVCodecContext, pkt_timebase) O(AVCodecContext, framerate)
  O(AVCodecContext, frame_size)
  O(AVChapter, id) O(AVChapter, time_base) O(AVChapter, start) O(AVChapter, end) O(AVChapter, metadata)
  printf("sizeof.AVChapter %zu\n", sizeof(AVChapter));
  O(AVFrame, pict_type) O(AVIOContext, error)
  V(AV_PIX_FMT_NV12) V(AV_SAMPLE_FMT_S32) V(AV_SAMPLE_FMT_FLTP) V(AV_SAMPLE_FMT_S16P) V(AV_SAMPLE_FMT_S32P)
  V(AV_CODEC_ID_MJPEG) V(AV_CODEC_ID_PNG) V(AV_CODEC_ID_AAC) V(AV_CODEC_ID_MP3) V(AV_CODEC_ID_HEVC)
  V(AV_CODEC_ID_ALAC) V(AV_CODEC_ID_FLAC) V(AVCOL_TRC_SMPTE2084) V(AVCOL_TRC_ARIB_STD_B67)
  V(AVIO_FLAG_WRITE) V(AV_DICT_DONT_OVERWRITE) V(AVERROR(ENOSPC)) V(AV_PICTURE_TYPE_NONE) V(FF_COMPLIANCE_NORMAL)
  return 0;
}
