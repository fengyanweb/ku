#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
/* Portable SHA-256 for canonical symbols and C source digests. No shell,
 * platform library, or external command is needed. */
#include "host.h"
#include <stdlib.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#include <string.h>

static uint32_t rotr(uint32_t x, unsigned n) { return (x >> n) | (x << (32 - n)); }

static void compress_block(uint32_t state[8], const uint8_t block[64]) {
    static const uint32_t k[64] = {
        0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
        0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
        0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
        0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
        0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
        0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
        0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
        0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2
    };
    uint32_t w[64];
    for (int i=0; i<16; i++) {
        const uint8_t *p = block + 4*i;
        w[i] = (uint32_t)p[0]<<24 | (uint32_t)p[1]<<16 | (uint32_t)p[2]<<8 | p[3];
    }
    for (int i=16; i<64; i++) {
        uint32_t x = w[i-15], y = w[i-2];
        w[i] = w[i-16] + (rotr(x,7)^rotr(x,18)^(x>>3)) + w[i-7] + (rotr(y,17)^rotr(y,19)^(y>>10));
    }
    uint32_t a=state[0], b=state[1], c=state[2], d=state[3];
    uint32_t e=state[4], f=state[5], g=state[6], h=state[7];
    for (int i=0; i<64; i++) {
        uint32_t t = h + (rotr(e,6)^rotr(e,11)^rotr(e,25)) + ((e&f)^(~e&g)) + k[i] + w[i];
        uint32_t u = (rotr(a,2)^rotr(a,13)^rotr(a,22)) + ((a&b)^(a&c)^(b&c));
        h=g; g=f; f=e; e=d+t; d=c; c=b; b=a; a=t+u;
    }
    state[0]+=a; state[1]+=b; state[2]+=c; state[3]+=d;
    state[4]+=e; state[5]+=f; state[6]+=g; state[7]+=h;
}

static const uint32_t initial[8] = {0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19};

static char *finish_hash(uint32_t state[8], const uint8_t *input, size_t len, uint64_t length) {
    uint8_t tail[128] = {0};
    size_t size = len < 56 ? 64 : 128;
    if (len) memcpy(tail, input, len);
    tail[len] = 0x80;
    for (int i=0; i<8; i++) tail[size-1-i] = (uint8_t)(((uint64_t)length * 8) >> (8*i));
    compress_block(state, tail);
    if (size == 128) compress_block(state, tail+64);
    char *digest = malloc(65);
    if (!digest) return NULL;
    for (int i=0; i<64; i++) digest[i] = "0123456789abcdef"[(state[i/8] >> (28-4*(i%8))) & 15];
    digest[64] = 0;
    return digest;
}

char *driver_sha256(const uint8_t *input, int64_t length) {
    uint32_t state[8];
    memcpy(state, initial, sizeof(state));
    size_t len = (size_t)length;
    while (len >= 64) {
        compress_block(state, input);
        input += 64;
        len -= 64;
    }
    return finish_hash(state, input, len, (uint64_t)length);
}

/* Binary compilers, objects and the full ledger exceed Ku's text limit.
 * Only read the initial length of a regular file, in fixed-size chunks. */
char *driver_file_digest(const char *path) {
    int fd = open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) return NULL;
    struct stat st;
    char *digest = NULL;
    if (fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_size < 0 || st.st_size > 256*1024*1024) goto done;
    uint32_t state[8];
    memcpy(state, initial, sizeof(state));
    uint8_t block[16384];
    size_t remaining = (size_t)st.st_size, extra = 0;
    while (remaining != 0) {
        size_t count = remaining < sizeof(block) ? remaining : sizeof(block);
        size_t n = 0;
        while (n < count) {
            ssize_t read_bytes = read(fd, block+n, count-n);
            if (read_bytes <= 0) goto done;
            n += (size_t)read_bytes;
        }
        remaining -= count;
        extra = count % 64;
        for (size_t i = 0; i < count-extra; i += 64) compress_block(state, block+i);
        if (extra) memmove(block, block+count-extra, extra);
    }
    uint8_t trailing;
    if (read(fd, &trailing, 1) == 0) digest = finish_hash(state, block, extra, (uint64_t)st.st_size);
done:
    close(fd);
    return digest;
}
