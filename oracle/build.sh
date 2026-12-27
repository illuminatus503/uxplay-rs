#!/usr/bin/env bash
# Regenerates crates/protocol/tests/data/vectors.txt with the C code in reference/.
# Needs gcc, OpenSSL and libplist. Not part of check.sh: the vectors are committed.
set -euo pipefail
cd "$(dirname "$0")/.."
lib=reference/lib
out=tmp/oracle
data=crates/protocol/tests/data
mkdir -p "$out"
# UxPlay disables the client side of srp.c: enable it in a copy.
sed -E 's|^#if 0( +/\* ?begin removed section [34] ?\*/)|#if 1\1|' "$lib/srp.c" >"$out/srp.c"
sed -E 's|^#if 0( +/\* ?begin removed section 4 ?\*/)|#if 1\1|' "$lib/srp.h" >"$out/srp.h"
sources=(oracle/oracle.c "$lib"/{airplay_video,byteutils,crypto,logger,mirror_buffer,pairing,raop_buffer,utils}.c "$out/srp.c")
playfair=("$lib"/playfair/{hand_garble,modified_md5,omg_hax,playfair,sap_hash}.c)
build() {
    local name=$1
    shift
    gcc -g -w -fno-strict-aliasing -I"$out" -I"$lib" "$@" "${sources[@]}" "${playfair[@]}" -o "$out/$name" \
        -Wl,--wrap=get_random_bytes,--wrap=BN_rand,--wrap=x25519_key_generate \
        $(pkg-config --cflags --libs libcrypto libplist-2.0) -lpthread -lm
}
build zero -O2 -ftrivial-auto-var-init=zero
"$out/zero" "$data/vectors.txt" "$data/master.m3u8" "$data/condensed.m3u8" >"$out/log.txt"
if [[ ${1:-} == playfair ]]; then
    # sap_hash reads a buffer that it does not fill completely: does it change the result?
    build pattern -O2 -ftrivial-auto-var-init=pattern
    build plain -O2
    build plain0 -O0
    for name in zero pattern plain plain0; do echo "$name $("$out/$name" playfair "${2:-20000}")"; done
fi
