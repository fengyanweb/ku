/* Standalone regression for the driver_run branch used by Run and StrictRun.
 * The same executable serves as the child, without a shell or external tools. */
#define _POSIX_C_SOURCE 200809L
#include "host.h"
#include <fcntl.h>
#include <stdio.h>
#include <string.h>

static uint64_t descriptors(void) {
    uint64_t bits = 0;
    for (int i = 0; i < 64; ++i) {
        if (fcntl(i, F_GETFD) >= 0) bits |= UINT64_C(1) << i;
    }
    return bits;
}

int main(int argc, char **argv) {
    if (argc == 2) {
        puts("child stdout");
        if (strcmp(argv[1], "quiet") != 0) fputs("child diagnostic\n", stderr);
        return strcmp(argv[1], "failure") == 0 ? 7 : 0;
    }
    if (argc != 5) return 2;
    uint64_t before = descriptors();
    char *message = driver_run(argv[1], ".", argv[2], 5, strcmp(argv[3], "strict") == 0);
    int mismatch = strcmp(message ? message : "<null>", argv[4]);
    driver_free(message);
    if (mismatch != 0) return 3;
    if (before != descriptors()) return 4;
    return 0;
}
