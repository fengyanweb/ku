/* Standalone test process. Inject faults only into this private translation
 * unit. The production bridge has no environment or testing switches. */
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static const char *mode;
static int calls;
static int allocations;
static ssize_t test_read(int fd, void *buf, size_t size) {
    ++calls;
    if (!strcmp(mode, "eintr") || (!strcmp(mode, "retry") && calls == 1)) {
        errno = EINTR;
        return -1;
    }
    if (!strcmp(mode, "io")) { errno = EIO; return -1; }
    if (!strcmp(mode, "short")) return 0;
    if (!strcmp(mode, "byte")) size = 1;
    ssize_t n = read(fd, buf, size);
    if (!strcmp(mode, "extra") && n == 0) {
        ((unsigned char *)buf)[0] = 'X';
        return 1;
    }
    return n;
}

static void *test_allocate(size_t len) {
    ++allocations;
    if ((!strcmp(mode, "digest-oom") && allocations == 1) ||
        (!strcmp(mode, "result-oom") && allocations == 2)) return NULL;
    return malloc(len);
}

#define read test_read
#define malloc test_allocate
#include "tree_stream.c"
#undef read
#undef malloc

static int live_descriptors(void) {
    int count = 0;
    for (int fd = 0; fd < 64; ++fd)
        if (fcntl(fd, F_GETFD) >= 0) ++count;
    return count;
}

int main(int argc, char **argv) {
    if (argc != 3) return 80;
    mode = argv[2];
    static char paths[256 * 513 + 2];
    size_t n = fread(paths, 1, sizeof paths, stdin);
    if (n == sizeof paths || ferror(stdin) || memchr(paths, 0, n)) return 81;
    paths[n] = 0;
    int before = live_descriptors();
    char *result = ku_tree_hash(argv[1], paths);
    if (live_descriptors() != before) return 82;
    if (!strcmp(mode, "eintr") && calls != 8) return 83;
    if (!result) {
        puts("!out of memory");
        return 2;
    }
    int status = result[0] == '!' ? 1 : 0;
    puts(result);
    ku_tree_free(result);
    return status;
}
