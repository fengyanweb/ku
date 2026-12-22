// A block always starts at a record boundary supplied by the caller.
// The descriptor is local to this call and never crosses the Ku ABI.
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE 1
#elif !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#define _FILE_OFFSET_BITS 64
#endif
#include "fileblock.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <io.h>
#include <fcntl.h>
#else
#include <fcntl.h>
#include <unistd.h>
#endif

enum { LIMIT = 65536 };

static FILE *open_regular(const char *path, int64_t size, int64_t offset) {
#if defined(_WIN32)
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, NULL, 0);
    if (n <= 1 || n > 32768) return NULL;
    wchar_t *name = malloc((size_t)n * sizeof(*name));
    if (!name) return NULL;
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, name, n)) {
        free(name);
        return NULL;
    }
    HANDLE h = CreateFileW(name, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
                            FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    free(name);
    if (h == INVALID_HANDLE_VALUE) return NULL;
    BY_HANDLE_FILE_INFORMATION meta;
    LARGE_INTEGER length, position;
    position.QuadPart = offset;
    if (GetFileType(h) != FILE_TYPE_DISK || !GetFileInformationByHandle(h, &meta) ||
        (meta.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) ||
        !GetFileSizeEx(h, &length) || length.QuadPart != size ||
        !SetFilePointerEx(h, position, NULL, FILE_BEGIN)) {
        CloseHandle(h);
        return NULL;
    }
    int fd = _open_osfhandle((intptr_t)h, _O_RDONLY | _O_BINARY | _O_NOINHERIT);
    if (fd < 0) { CloseHandle(h); return NULL; }
    FILE *file = _fdopen(fd, "rb");
    if (!file) _close(fd);
#else
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW);
    if (fd < 0) return NULL;
    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size != size ||
        lseek(fd, (off_t)offset, SEEK_SET) != offset) {
        close(fd);
        return NULL;
    }
    FILE *file = fdopen(fd, "rb");
    if (!file) close(fd);
#endif
    return file;
}

// A doubled quote flips twice. Invalid CSV syntax is left to the Ku CSV parser.
static size_t boundary(const char *s, size_t count, int csv, int peek, int first) {
    int quoted = 0;
    size_t end = 0;
    for (size_t i = 0; i < count; ++i) {
        if (csv && s[i] == '"') quoted = !quoted;
        if (quoted) continue;
        if (s[i] == '\n' ||
            (csv && s[i] == '\r' && (i + 1 < count ? s[i+1] : peek) != '\n')) {
            end = i + 1;
            if (first) return end;
        }
    }
    return end;
}

char *ku_fileblock_read(const char *path, int64_t offset, int64_t size, int mode) {
    if (!path || offset < 0 || size < offset || (mode < 0 || mode > 2)) return NULL;
    FILE *file = open_regular(path, size, offset);
    if (!file) return NULL;
    int64_t left = size - offset;
    size_t n = left > LIMIT ? LIMIT : (size_t)left;
    char *s = malloc(n + 1);
    int ok = s && fread(s, 1, n, file) == n && !ferror(file);
    // A CR exactly at the limit can end a record. Look ahead only to
    // distinguish it from CRLF, without consuming the next record's offset.
    int peek = EOF;
    if (ok && mode && left > LIMIT && s[n-1] == '\r') {
        peek = fgetc(file);
        if (peek == EOF) ok = 0;
    }
    size_t end = ok && left > LIMIT ? boundary(s, n, mode, peek, 0) : n;
    // The original ReadBlock retains its strict 64 KiB bound. The CSV reader
    // may span four blocks for *one* record. Do not return subsequent rows
    // here, or the per-batch field count could exceed the Ku CSV contract.
    if (ok && mode == 2 && !end && left > LIMIT) {
        size_t cap = left > 4 * LIMIT ? 4 * LIMIT : (size_t)left;
        char *large = realloc(s, cap + 1);
        if (!large) ok = 0;
        else {
            s = large;
            if (peek != EOF) s[n++] = (char)peek;
            ok = fread(s+n, 1, cap-n, file) == cap-n && !ferror(file);
            if (ok) {
                peek = EOF;
                if (left > (int64_t)cap && s[cap-1] == '\r') {
                    peek = fgetc(file);
                    if (peek == EOF) ok = 0;
                }
                end = boundary(s, cap, 1, peek, 1);
                if (!end && left == (int64_t)cap) end = cap;
            }
        }
    }
    if (fclose(file) != 0 || !ok) { free(s); return NULL; }
    if ((n && !end) || memchr(s, 0, end)) { free(s); return NULL; }
    s[end] = 0;
    return s;
}

void ku_fileblock_release(char *text) { free(text); }
