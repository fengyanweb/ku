/* Scanner-only compilation unit. The stage5 driver's SHA implementation is
 * included once, not also linked as a separate compilation unit. */
#include "sha256.c"
#include "tree_stream.h"
#include <errno.h>
#include <stdbool.h>
#include <limits.h>

enum {
    TREE_PAYLOAD = 10000000, /* src/package.rs MAX_PACKAGE_BYTES, before framing */
    TREE_PATH = 512, TREE_FILES = 256, TREE_DEPTH = 16, /* packages/tree.ku */
    TREE_READ = 16384, TREE_HEADER = 32
};

typedef struct {
    uint32_t state[8];
    uint8_t tail[64];
    uint64_t total;
} TreeHash;

static void tree_update(TreeHash *h, const void *source, size_t n) {
    const uint8_t *p = source;
    size_t used = (size_t)(h->total % 64);
    h->total += n;
    if (used) {
        size_t extra = n < 64 - used ? n : 64 - used;
        memcpy(h->tail + used, p, extra);
        if (used + extra < 64) return;
        compress_block(h->state, h->tail);
        n -= extra;
        p += extra;
    }
    while (n >= 64) {
        compress_block(h->state, p);
        n -= 64;
        p += 64;
    }
    if (n) memcpy(h->tail, p, n);
}

static void tree_length(TreeHash *h, uint64_t value) {
    uint8_t le[8];
    for (unsigned i = 0; i < 8; ++i) le[i] = (uint8_t)(value >> (8 * i));
    tree_update(h, le, sizeof le);
}

/* Same scalar constraints as ku_fs_utf8_valid; continuation state may
 * cross a chunk boundary but may never continue across distinct files. */
typedef struct { unsigned need, low, high; } TreeUtf8;

static bool tree_utf8(TreeUtf8 *u, const uint8_t *data, size_t n) {
    for (size_t i = 0; i < n; ++i) {
        uint8_t ch = data[i];
        if (u->need) {
            if (ch < u->low || ch > u->high) return false;
            --u->need;
            u->low = 0x80;
            u->high = 0xbf;
        } else if (ch >= 0x80) {
            if (ch < 0xc2 || ch > 0xf4) return false;
            u->need = ch < 0xe0 ? 1 : ch < 0xf0 ? 2 : 3;
            u->low = ch == 0xe0 ? 0xa0 : ch == 0xf0 ? 0x90 : 0x80;
            u->high = ch == 0xed ? 0x9f : ch == 0xf4 ? 0x8f : 0xbf;
        }
    }
    return true;
}

/* Compare path components, not the joined string: a/x precedes a.txt.
 * collect() in Ku owns selection and sorting, the bridge never reorders. */
static bool tree_before(const char *a, const char *b) {
    while (*a && *a == *b) { ++a; ++b; }
    if (*a == *b) return false;
    if (!*a || !*b) return !*a;
    if (*a == '/' || *b == '/') return *a == '/';
    return (unsigned char)*a < (unsigned char)*b;
}

static bool tree_component(const char *p, size_t n) {
    return n && n <= NAME_MAX && !(n == 1 && *p == '.') &&
        !(n == 2 && p[0] == '.' && p[1] == '.');
}

static int tree_dir(int parent, const char *p, size_t n) {
    if (!tree_component(p, n)) return -1;
    char component[NAME_MAX + 1];
    memcpy(component, p, n);
    component[n] = 0;
    return openat(parent, component, O_RDONLY | O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC);
}

static int tree_root(const char *root) {
    if (!root || root[0] != '/' || !root[1] || strnlen(root, PATH_MAX) >= PATH_MAX)
        return -1;
    int fd = open("/", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    const char *p = root + 1;
    while (fd >= 0) {
        const char *end = strchr(p, '/');
        int next = tree_dir(fd, p, end ? (size_t)(end - p) : strlen(p));
        close(fd);
        fd = next;
        if (!end) break;
        p = end + 1;
    }
    return fd;
}

static bool tree_same(const struct stat *a, const struct stat *b) {
    if (a->st_dev != b->st_dev || a->st_ino != b->st_ino ||
        a->st_size != b->st_size || !S_ISREG(b->st_mode)) return false;
#ifdef __APPLE__
    return a->st_mtimespec.tv_sec == b->st_mtimespec.tv_sec &&
        a->st_mtimespec.tv_nsec == b->st_mtimespec.tv_nsec &&
        a->st_ctimespec.tv_sec == b->st_ctimespec.tv_sec &&
        a->st_ctimespec.tv_nsec == b->st_ctimespec.tv_nsec;
#else
    return a->st_mtim.tv_sec == b->st_mtim.tv_sec &&
        a->st_mtim.tv_nsec == b->st_mtim.tv_nsec &&
        a->st_ctim.tv_sec == b->st_ctim.tv_sec &&
        a->st_ctim.tv_nsec == b->st_ctim.tv_nsec;
#endif
}

static int tree_file(int root, const char *name, struct stat *info) {
    const char *p = name;
    int parent = root, fd = -1;
    size_t depth = 0;
    const char *end;
    while ((end = strchr(p, '/')) != NULL) {
        if (++depth > TREE_DEPTH) goto done;
        int next = tree_dir(parent, p, (size_t)(end - p));
        if (next < 0) goto done;
        if (parent != root) close(parent);
        parent = next;
        p = end + 1;
    }
    struct stat before;
    if (!tree_component(p, strlen(p)) ||
        fstatat(parent, p, &before, AT_SYMLINK_NOFOLLOW) ||
        !S_ISREG(before.st_mode) || before.st_size < 0) goto done;
    fd = openat(parent, p, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
    if (fd >= 0 && (fstat(fd, info) || !tree_same(&before, info))) {
        close(fd);
        fd = -1;
    }
done:
    if (parent != root) close(parent);
    return fd;
}

static ssize_t tree_read(int fd, void *data, size_t n) {
    for (unsigned attempt = 0; attempt < 8; ++attempt) {
        ssize_t got = read(fd, data, n);
        if (got >= 0 || errno != EINTR) return got;
    }
    return -1;
}

static const char *tree_body(int fd, const struct stat *info,
                             TreeHash *hash, char *header) {
    uint8_t buf[TREE_READ];
    TreeUtf8 utf = {0};
    size_t n = (size_t)info->st_size, len = 0;
    bool scanning = header != NULL;
    while (n) {
        ssize_t got = tree_read(fd, buf, n < sizeof buf ? n : sizeof buf);
        if (got <= 0) return "!short or failed package read";
        if (!tree_utf8(&utf, buf, (size_t)got)) return "!invalid UTF-8 in package";
        if (scanning) {
            for (ssize_t i = 0; i < got; ++i) {
                if (buf[i] == '\n') {
                    if (len && header[len - 1] == '\r') --len;
                    scanning = false;
                    break;
                }
                if (len == TREE_HEADER || !buf[i] || buf[i] >= 0x80) {
                    /* provider() will reject any unsupported header. */
                    len = 0;
                    scanning = false;
                    break;
                }
                header[len++] = (char)buf[i];
            }
        }
        tree_update(hash, buf, (size_t)got);
        n -= (size_t)got;
    }
    if (utf.need) return "!incomplete UTF-8 in package";
    if (header) header[len] = 0;
    struct stat after;
    if (tree_read(fd, buf, 1) || fstat(fd, &after) || !tree_same(info, &after))
        return "!package source changed while reading";
    return NULL;
}

static const char *tree_feed(int root, const char *paths, TreeHash *hash, char *header) {
    size_t left = TREE_PAYLOAD;
    bool manifest = false, descriptor = false;
    unsigned files = 0;
    char previous[TREE_PATH + 1] = {0};
    while (*paths) {
        const char *end = strchr(paths, '\n');
        if (!end || end == paths || end - paths > TREE_PATH || ++files > TREE_FILES)
            return "!invalid package path list";
        size_t len = (size_t)(end - paths);
        char path[TREE_PATH + 1];
        memcpy(path, paths, len);
        path[len] = 0;
        TreeUtf8 utf = {0};
        if (!tree_utf8(&utf, (const uint8_t *)path, len) || utf.need ||
            strchr(path, '\\') || strchr(path, '\r') || !tree_before(previous, path))
            return "!invalid or unordered package paths";
        memcpy(previous, path, len + 1);
        bool meta = !strcmp(path, "src/ku.interop");
        if (meta) descriptor = true;
        if (!strcmp(path, "ku.mod")) manifest = true;
        struct stat info;
        int fd = tree_file(root, path, &info);
        if (fd < 0) return "!expected a regular package file without links";
        if ((uint64_t)info.st_size > left) {
            close(fd);
            return "!package source exceeds checksum limits";
        }
        left -= (size_t)info.st_size;
        tree_length(hash, len);
        tree_update(hash, path, len);
        tree_length(hash, (uint64_t)info.st_size);
        const char *error = tree_body(fd, &info, hash, meta ? header : NULL);
        if (close(fd) && !error) error = "!failed to close package file";
        if (error) return error;
        paths = end + 1;
    }
    if (!manifest || !descriptor) return "!expected authenticated ku.mod and src/ku.interop";
    return NULL;
}

char *ku_tree_hash(const char *root, const char *paths) {
    if (!paths || strnlen(paths, TREE_FILES * (TREE_PATH + 1) + 1) > TREE_FILES * (TREE_PATH + 1))
        return strdup("!invalid package path list");
    int fd = tree_root(root);
    if (fd < 0) return strdup("!expected a canonical package directory without links");
    TreeHash hash = {0};
    memcpy(hash.state, initial, sizeof hash.state);
    static const char domain[] = "ku-package-tree-v1";
    tree_update(&hash, domain, sizeof domain); /* including trailing zero */
    char header[TREE_HEADER + 1] = {0};
    const char *error = tree_feed(fd, paths, &hash, header);
    if (close(fd) && !error) error = "!failed to close package directory";
    if (error) return strdup(error);
    char *hex = finish_hash(hash.state, hash.tail, hash.total % 64, hash.total);
    if (!hex) return NULL;
    size_t size = strlen(header) + 1;
    char *out = malloc(64 + size);
    if (out) {
        memcpy(out, hex, 64);
        memcpy(out + 64, header, size);
    }
    free(hex);
    return out;
}

void ku_tree_free(char *value) {
    free(value);
}

/* A separate projection for the private C package. Never return the contents
 * of a large source as a Ku string. The caller re-hashes the destination
 * with PackageDigest before reading even its first declaration. */
static int ku_locked_create(int root, const char *path) {
    const char *p = path;
    const char *slash;
    int parent = root, result = -1;
    size_t depth = 0;
    while ((slash = strchr(p, '/')) != NULL) {
        size_t n = (size_t)(slash - p);
        if (++depth > TREE_DEPTH || !tree_component(p, n)) goto done;
        char part[NAME_MAX + 1];
        memcpy(part, p, n);
        part[n] = 0;
        if (mkdirat(parent, part, 0700) && errno != EEXIST) goto done;
        int next = tree_dir(parent, part, n);
        if (next < 0) goto done;
        if (parent != root) close(parent);
        parent = next;
        p = slash + 1;
    }
    if (tree_component(p, strlen(p))) {
        result = openat(parent, p, O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW|O_CLOEXEC, 0600);
    }
done:
    if (parent != root) close(parent);
    return result;
}

static bool ku_locked_payload(int src, int dst, const struct stat *before) {
    unsigned char block[TREE_READ];
    size_t left = (size_t)before->st_size;
    while (left) {
        ssize_t n = tree_read(src, block, left < sizeof block ? left : sizeof block);
        if (n <= 0) return false;
        size_t off = 0;
        unsigned interrupted = 0;
        while (off < (size_t)n) {
            ssize_t w = write(dst, block + off, (size_t)n - off);
            if (w < 0 && errno == EINTR && ++interrupted <= 8) continue;
            if (w <= 0) return false;
            off += (size_t)w;
        }
        left -= (size_t)n;
    }
    struct stat after;
    return tree_read(src, block, 1) == 0 && fstat(src, &after) == 0 &&
        tree_same(before, &after);
}

static bool ku_locked_entries(int src, int dst, const char *paths) {
    size_t files = 0, left = TREE_PAYLOAD;
    char previous[TREE_PATH + 1] = {0};
    while (*paths) {
        const char *end = strchr(paths, '\n');
        if (!end || end == paths || end - paths > TREE_PATH || ++files > TREE_FILES) return false;
        size_t n = (size_t)(end - paths);
        char path[TREE_PATH + 1];
        memcpy(path, paths, n);
        path[n] = 0;
        if (strchr(path, '\\') || strchr(path, '\r') || !tree_before(previous, path)) return false;
        memcpy(previous, path, n + 1);
        struct stat info;
        int in = tree_file(src, path, &info);
        if (in < 0) return false;
        bool ok = (uint64_t)info.st_size <= left;
        if (ok) {
            int out = ku_locked_create(dst, path);
            ok = out >= 0 && ku_locked_payload(in, out, &info);
            if (out >= 0 && close(out)) ok = false;
            left -= (size_t)info.st_size;
        }
        if (close(in) || !ok) return false;
        paths = end + 1;
    }
    return files != 0;
}

/* -1 means the caller owns no directory. 1 means partial contents in the
 * newly created directory, to be removed by the same cleanup as a failed
 * digest comparison. Never walk or remove an existing directory. */
int ku_tree_stage_c(const char *root, const char *paths, const char *dest) {
    int answer = -1;
    if (!paths || strnlen(paths, TREE_FILES * (TREE_PATH + 1) + 1) > TREE_FILES * (TREE_PATH + 1))
        return -1;
    int src = tree_root(root);
    if (src < 0) return -1;
    int out = tree_root(dest);
    if (out >= 0) {
        static const char leaf[] = ".ku-interop-pkg";
        if (mkdirat(out, leaf, 0700) == 0) {
            answer = 1;
            int dst = tree_dir(out, leaf, sizeof leaf - 1);
            if (dst >= 0) {
                bool copied = ku_locked_entries(src, dst, paths);
                if (!close(dst) && copied) answer = 0;
            }
        }
        close(out);
    }
    close(src);
    return answer;
}
