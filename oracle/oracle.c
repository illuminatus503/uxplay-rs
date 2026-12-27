/* Produces test vectors with the original C code of UxPlay (GPL-3.0-or-later).
 * Output: one "name value" per line; binary values in hexadecimal.
 * Random numbers are replaced (see build.sh, --wrap) to make the output repeatable. */
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <openssl/bn.h>
#include <openssl/evp.h>
typedef struct airplay_video_s airplay_video_t;
#include "raop.h"
#include "airplay_video.h"
#include "crypto.h"
#include "logger.h"
#include "mirror_buffer.h"
#include "pairing.h"
#include "raop_buffer.h"
#include "srp.h"
#include "playfair/playfair.h"

struct x25519_key_s { EVP_PKEY *pkey; };
bool filter_master_playlist(char **master, const char *profile, logger_t *logger);
char *adjust_master_playlist(char *data, int len, const char *prefix, char *local_prefix);
char *adjust_yt_condensed_playlist(const char *playlist, int n_chunks);

/* From raop.c, which would need the whole server. */
const char *get_codec_string(hls_video_codec_t codec) {
    static const char *names[] = { "AVC", "HEVC", "VP9", "AV1" };
    return codec < UNKNOWN ? names[codec] : NULL;
}

static FILE *out;
static uint32_t state = 1;

static unsigned char next_byte(void) {
    state = state * 1103515245u + 12345u;
    return (unsigned char) (state >> 16);
}
static void fill(unsigned char *buf, int len) {
    for (int i = 0; i < len; i++) buf[i] = next_byte();
}
int __wrap_get_random_bytes(unsigned char *buf, int num) {
    memset(buf, 0x5b, num);
    return 1;
}
int __wrap_BN_rand(BIGNUM *n, int bits, int top, int bottom) {
    unsigned char bytes[256];
    (void) top; (void) bottom;
    memset(bytes, 0x33, sizeof(bytes));
    BN_bin2bn(bytes, bits / 8, n);
    return 1;
}
x25519_key_t *__wrap_x25519_key_generate(void) {
    unsigned char private_key[32];
    memset(private_key, 0x21, 32);
    x25519_key_t *key = calloc(1, sizeof(*key));
    key->pkey = EVP_PKEY_new_raw_private_key(EVP_PKEY_X25519, NULL, private_key, 32);
    return key;
}
static void hex(const char *name, const void *data, int len) {
    fprintf(out, "%s ", name);
    for (int i = 0; i < len; i++) fprintf(out, "%02x", ((const unsigned char *) data)[i]);
    fprintf(out, "\n");
}
static void text(const char *name, const char *value) {
    hex(name, value, (int) strlen(value));
}

static void pair_verify(void) {
    int result;
    pairing_t *server = pairing_init_generate("02:00:5E:10:20:30", "", &result);
    pairing_t *client = pairing_init_generate("client", "", &result);
    unsigned char server_pk[32], client_pk[32];
    pairing_get_public_key(server, server_pk);
    pairing_get_public_key(client, client_pk);
    hex("server_ed25519", server_pk, 32);
    hex("client_ed25519", client_pk, 32);

    /* the client's X25519 key */
    unsigned char private_key[32], ecdh[32], ours[32], signature[64], secret[32];
    memset(private_key, 0x77, 32);
    x25519_key_t key = { EVP_PKEY_new_raw_private_key(EVP_PKEY_X25519, NULL, private_key, 32) };
    x25519_key_get_raw(ecdh, &key);
    hex("client_x25519", ecdh, 32);

    pairing_session_t *session = pairing_session_init(server);
    pairing_session_handshake(session, ecdh, client_pk);
    pairing_session_get_public_key(session, ours);
    pairing_session_get_signature(session, signature);
    hex("server_x25519", ours, 32);
    hex("server_signature", signature, 64);
    pairing_get_ecdh_secret_key(session, secret);
    hex("ecdh_secret", secret, 32);

    /* the client's proof, checked by the C server */
    unsigned char message[64], proof[128] = { 0 }, digest[64], aes_key[16], aes_iv[16];
    memcpy(message, ecdh, 32);
    memcpy(message + 32, ours, 32);
    ed25519_key_t *client_key = ed25519_key_generate("client", "", &result);
    ed25519_sign(proof + 64, 64, message, 64, client_key);
    const char *salts[2] = { "Pair-Verify-AES-Key", "Pair-Verify-AES-IV" };
    for (int i = 0; i < 2; i++) {
        sha_ctx_t *ctx = sha_init();
        sha_update(ctx, (const unsigned char *) salts[i], (int) strlen(salts[i]));
        sha_update(ctx, secret, 32);
        sha_final(ctx, digest, NULL);
        sha_destroy(ctx);
        memcpy(i ? aes_iv : aes_key, digest, 16);
    }
    aes_ctx_t *aes = aes_ctr_init(aes_key, aes_iv);
    aes_ctr_encrypt(aes, proof, proof, 128);
    if (pairing_session_finish(session, proof + 64)) { fprintf(stderr, "proof refused\n"); exit(1); }
    hex("client_proof", proof + 64, 64);
}

static void pin(void) {
    int result, len_salt, len_pk, len_a, len_m;
    const char *salt;
    char *pk;
    pairing_t *server = pairing_init_generate("02:00:5E:10:20:30", "", &result);
    pairing_session_t *session = pairing_session_init(server);
    srp_new_user(session, server, "client-id", "0123", &salt, &len_salt, &pk, &len_pk);
    hex("srp_salt", salt, len_salt);
    hex("srp_b_public", pk, len_pk);

    struct SRPUser *user = srp_user_new(SRP_SHA, SRP_NG, "client-id", (const unsigned char *) "0123",
                                        4, NULL, NULL, 1);
    const char *name;
    const unsigned char *a, *m;
    srp_user_start_authentication(user, &name, &a, &len_a);
    srp_user_process_challenge(user, (const unsigned char *) salt, len_salt,
                               (const unsigned char *) pk, len_pk, &m, &len_m);
    hex("srp_a_public", a, len_a);
    unsigned char proof[20], epk[32], sealed[32], tag[16], digest[64], key[16], iv[16];
    memcpy(proof, m, 20);
    hex("srp_client_proof", proof, 20);
    if (srp_validate_proof(session, server, a, len_a, proof, 20)) { fprintf(stderr, "srp refused\n"); exit(1); }
    hex("srp_server_proof", proof, 20);
    int len_k;
    const unsigned char *k = srp_user_get_session_key(user, &len_k);
    hex("srp_key", k, len_k);

    const char *salts[2] = { "Pair-Setup-AES-Key", "Pair-Setup-AES-IV" };
    for (int i = 0; i < 2; i++) {
        sha_ctx_t *ctx = sha_init();
        sha_update(ctx, (const unsigned char *) salts[i], (int) strlen(salts[i]));
        sha_update(ctx, k, len_k);
        sha_final(ctx, digest, NULL);
        sha_destroy(ctx);
        memcpy(i ? iv : key, digest, 16);
    }
    iv[15]++;
    memset(epk, 0x42, 32);
    gcm_encrypt(epk, 32, sealed, key, iv, tag);
    hex("pin_client_epk", sealed, 32);
    hex("pin_client_tag", tag, 16);
    if (srp_confirm_pair_setup(session, server, sealed, tag) <= 0) { fprintf(stderr, "epk refused\n"); exit(1); }
    hex("pin_server_epk", sealed, 32);
    hex("pin_server_tag", tag, 16);
}

static void streams(logger_t *logger) {
    unsigned char key[16], iv[16], packet[600], plain[600];
    fill(key, 16);
    fill(iv, 16);
    hex("stream_key", key, 16);
    hex("stream_iv", iv, 16);
    mirror_buffer_t *mirror = mirror_buffer_init(logger, key);
    uint64_t id = 13246886412897462953ull;
    mirror_buffer_init_aes(mirror, &id);
    /* The C code corrupts packets smaller than the rest of the previous AES block; real
     * frames are never that small. */
    const int sizes[] = { 5, 16, 40, 100, 17, 33, 599, 64, 31 };
    for (int i = 0; i < 9; i++) {
        fill(packet, sizes[i]);
        hex("mirror_encrypted", packet, sizes[i]);
        mirror_buffer_decrypt(mirror, packet, plain, sizes[i]);
        hex("mirror_plain", plain, sizes[i]);
    }
    raop_buffer_t *audio = raop_buffer_init(logger, key, iv);
    const int audio_sizes[] = { 16, 17, 95, 256, 3 };
    for (int i = 0; i < 5; i++) {
        unsigned int len;
        fill(packet, 12 + audio_sizes[i]);
        hex("audio_encrypted", packet + 12, audio_sizes[i]);
        raop_buffer_decrypt(audio, packet, plain, audio_sizes[i], &len);
        hex("audio_plain", plain, len);
    }
}

static void playfair(void) {
    for (int i = 0; i < 40; i++) {
        unsigned char message[164], ekey[72], key[16];
        fill(message, 164);
        fill(ekey, 72);
        message[12] = i % 4;
        hex("playfair_message", message, 164);
        hex("playfair_ekey", ekey, 72);
        playfair_decrypt(message, ekey, key);
        hex("playfair_key", key, 16);
    }
}

static char *read_file(const char *path) {
    static char data[200000];
    FILE *f = fopen(path, "rb");
    if (!f) { perror(path); exit(1); }
    data[fread(data, 1, sizeof(data) - 1, f)] = '\0';
    fclose(f);
    return strdup(data);
}

static void playlists(const char *master_path, const char *media_path, logger_t *logger) {
    const char *profiles[] = { "AVC:1080;HEVC:0;VP9:0;AV1:0", "AVC:1080,720;VP9:1440" };
    const char *langs[][3] = { { NULL, NULL, "es-ES:en" }, { "fr:en", NULL, "es" },
                               { NULL, "en", "de" }, { "de", NULL, "ja" }, { NULL, NULL, "ja" } };
    for (int p = 0; p < 2; p++) {
        char *master = read_file(master_path);
        if (!filter_master_playlist(&master, profiles[p], logger)) exit(1);
        text("hls_filtered", master);
        for (int l = 0; l < 5; l++) {
            airplay_video_t *video = airplay_video_init((raop_t *) 1, 7301, langs[l][0], langs[l][1], langs[l][2]);
            char *chosen = select_master_playlist_language(video, strdup(master));
            text("hls_language", chosen);
            char **uris;
            int n;
            create_media_uri_table("mlhls://localhost", chosen, (int) strlen(chosen), &uris, &n);
            for (int i = 0; i < n; i++) text("hls_uri", uris[i]);
            text("hls_rewritten", adjust_master_playlist(chosen, (int) strlen(chosen), "mlhls://localhost",
                                                         get_uri_local_prefix(video)));
        }
    }
    char *media = read_file(media_path);
    float duration;
    bool endlist;
    int count = analyze_media_playlist(media, &duration, &endlist);
    text("hls_expanded", adjust_yt_condensed_playlist(media, count));
}

/* Many PlayFair results in one hash, to compare builds. */
static int playfair_hash(int rounds) {
    unsigned char message[164], ekey[72], key[16], digest[64];
    sha_ctx_t *ctx = sha_init();
    for (int i = 0; i < rounds; i++) {
        fill(message, 164);
        fill(ekey, 72);
        message[12] = i % 4;
        playfair_decrypt(message, ekey, key);
        sha_update(ctx, key, 16);
    }
    sha_final(ctx, digest, NULL);
    for (int i = 0; i < 16; i++) printf("%02x", digest[i]);
    printf("\n");
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "playfair")) return playfair_hash(atoi(argv[2]));
    if (argc != 4) return 2;
    out = fopen(argv[1], "w");
    logger_t *logger = logger_init();
    logger_set_level(logger, LOGGER_ERR);
    pair_verify();
    pin();
    streams(logger);
    playfair();
    playlists(argv[2], argv[3], logger);
    return fclose(out);
}
