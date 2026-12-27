/* Writes AAC-ELD packets like those of an iPhone: a 1 kHz tone, 480 samples per packet, stereo,
 * 44100 Hz. Each one is preceded by its length in two big-endian bytes. Needs libfdk-aac, which
 * is not part of this project. */
#include <fdk-aac/aacenc_lib.h>
#include <math.h>
#include <stdio.h>

int main(void) {
    HANDLE_AACENCODER encoder;
    if (aacEncOpen(&encoder, 0, 2) != AACENC_OK) return 1;
    aacEncoder_SetParam(encoder, AACENC_AOT, AOT_ER_AAC_ELD);
    aacEncoder_SetParam(encoder, AACENC_SAMPLERATE, 44100);
    aacEncoder_SetParam(encoder, AACENC_CHANNELMODE, MODE_2);
    aacEncoder_SetParam(encoder, AACENC_GRANULE_LENGTH, 480);
    aacEncoder_SetParam(encoder, AACENC_SBR_MODE, 0);
    aacEncoder_SetParam(encoder, AACENC_BITRATE, 96000);
    aacEncoder_SetParam(encoder, AACENC_TRANSMUX, TT_MP4_RAW);
    if (aacEncEncode(encoder, NULL, NULL, NULL, NULL) != AACENC_OK) return 2;
    AACENC_InfoStruct info;
    aacEncInfo(encoder, &info);
    for (unsigned i = 0; i < info.confSize; i++) fprintf(stderr, "%02x", info.confBuf[i]);
    fprintf(stderr, " %u samples\n", info.frameLength);
    int n = 0;
    for (int packet = 0; packet < 60; packet++) {
        INT_PCM pcm[960];
        for (int i = 0; i < 480; i++, n++)
            pcm[2 * i] = pcm[2 * i + 1] = (INT_PCM) (8000 * sin(2 * M_PI * 1000 * n / 44100));
        void *in = pcm;
        unsigned char data[2048];
        void *out = data;
        INT in_size = sizeof pcm, in_width = 2, in_id = IN_AUDIO_DATA;
        INT out_size = sizeof data, out_width = 1, out_id = OUT_BITSTREAM_DATA;
        AACENC_BufDesc input = {1, &in, &in_id, &in_size, &in_width};
        AACENC_BufDesc output = {1, &out, &out_id, &out_size, &out_width};
        AACENC_InArgs in_args = {960, 0};
        AACENC_OutArgs out_args = {0};
        if (aacEncEncode(encoder, &input, &output, &in_args, &out_args) != AACENC_OK) return 3;
        if (out_args.numOutBytes > 0) {
            putchar(out_args.numOutBytes >> 8);
            putchar(out_args.numOutBytes & 255);
            fwrite(data, 1, out_args.numOutBytes, stdout);
        }
    }
    aacEncClose(&encoder);
    return 0;
}
