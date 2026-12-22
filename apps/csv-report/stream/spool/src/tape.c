// Private, sequential CLI adapter for sorting and replaying opaque records.
// The language code owns parsing, validation, statistics and serialization.
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE 1
#elif !defined(_WIN32)
#define _GNU_SOURCE 1
#define _POSIX_C_SOURCE 200809L
#define _FILE_OFFSET_BITS 64
#endif
#include "tape.h"
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <math.h>
#include <locale.h>
#if defined(__APPLE__)
#include <xlocale.h>
#endif
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <io.h>
#include <fcntl.h>
#include <wchar.h>
#else
#include <signal.h>
#include <unistd.h>
#include <fcntl.h>
#endif

enum {
    ROWS = 65536, BYTES = 4 * 1024 * 1024, RUNS = 96,
    // json.encode may expand even a tiny input like 1e-300 to a decimal.
    // Allow 384 dtoa bytes + ".0", uint32 group, comma and newline.
    NUMBER_WIRE = 400,
    PAYLOAD = 1000000, DISK = 512 * 1024 * 1024,
    FILL = 0, ORIGINAL = 1, SORTED = 2, COMMA = 3
};
typedef struct {
    double key;
    uint32_t group, size, offset, missing;
} Entry;
typedef struct {
    FILE *file;
    Entry head;
    size_t left, id;
} Run;
typedef struct {
    FILE *order, *output;
#ifdef _WIN32
    _locale_t numeric;
#else
    locale_t numeric;
#endif
    int mode, phase, first;
    size_t disk, used, count, nruns, queued;
    Entry *items;
    char *arena;
    Run runs[RUNS], *queue[RUNS];
} Job;
// Never shared with a worker or another project. The CLI owns a single job
// on its main thread and calls Close in both success and failure paths.
static _Thread_local Job *job;

static FILE *scratch(void) {
#if defined(_WIN32)
    wchar_t dir[MAX_PATH+1], name[MAX_PATH+64];
    DWORD len = GetTempPathW(MAX_PATH, dir);
    if (!len || len >= MAX_PATH) return NULL;
    for (int i = 0; i < 32; ++i) {
        if (swprintf(name, MAX_PATH+64, L"%lsku-tape-%lu-%zu-%d", dir,
            GetCurrentProcessId(), job->nruns, i) < 0) return NULL;
        HANDLE f = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL,
            CREATE_NEW, FILE_FLAG_DELETE_ON_CLOSE | FILE_ATTRIBUTE_TEMPORARY, NULL);
        if (f != INVALID_HANDLE_VALUE) {
            int fd = _open_osfhandle((intptr_t)f, _O_BINARY | _O_RDWR | _O_NOINHERIT);
            if (fd < 0) { CloseHandle(f); return NULL; }
            FILE *fp = _fdopen(fd, "w+b");
            if (!fp) _close(fd);
            return fp;
        }
        if (GetLastError() != ERROR_FILE_EXISTS) break;
    }
    return NULL;
#else
    // POSIX tmpfile has no persistent directory entry once opened.
    FILE *f = tmpfile();
    if (f && fcntl(fileno(f), F_SETFD, FD_CLOEXEC) != 0) {
        fclose(f);
        return NULL;
    }
    return f;
#endif
}

static int reserve(size_t n) {
    if (n > DISK-job->disk) return 0;
    job->disk += n;
    return 1;
}

int ku_tape_begin(int mode) {
    if (job || mode < 0 || mode > 2) return 1;
    job = calloc(1, sizeof(*job));
    if (!job) return 2;
    job->mode = mode;
    job->output = scratch();
    if (mode == 1) job->order = scratch();
    if (!job->output || (mode == 1 && !job->order)) {
        ku_tape_close(0, "");
        return 2;
    }
    return 0;
}

static int key_order(const Entry *a, const Entry *b) {
    if (a->group != b->group) return a->group < b->group ? -1 : 1;
    if (a->missing != b->missing) return a->missing ? 1 : -1;
    if (a->key == b->key) return 0;
    return (a->key < b->key) != (job->mode == 2) ? -1 : 1;
}

static int within_run(const void *x, const void *y) {
    const Entry *a = x, *b = y;
    int cmp = key_order(a,b);
    if (cmp) return cmp;
    return (a->offset > b->offset) - (a->offset < b->offset);
}

static int spill(void) {
    if (!job->count) return 0;
    if (job->nruns == RUNS) return 3;
    Run *r = &job->runs[job->nruns];
    if (!(r->file = scratch())) return 2;
    r->id = job->nruns++;
    r->left = job->count;
    qsort(job->items, job->count, sizeof(Entry), within_run);
    for (size_t i = 0; i < job->count; i++) {
        const Entry *e = job->items+i;
        if (fwrite(e, sizeof(*e), 1, r->file) != 1 ||
            fwrite(job->arena+e->offset, 1, e->size, r->file) != e->size) return 5;
    }
    if (fflush(r->file) || fseek(r->file, 0, SEEK_SET)) return 5;
    job->count = job->used = 0;
    return 0;
}

int ku_tape_push(int64_t group, const char *key, const char *text) {
    if (!job || job->phase != FILL || !key || !text ||
        group < 0 || group > UINT32_MAX) return 1;
    size_t n = strlen(text);
    if (!n || n > PAYLOAD || (job->order && (n > NUMBER_WIRE || text[n-1] != '\n'
        || memchr(text,'\n',n-1)))) return 1;
    Entry e = {0};
    e.group = (uint32_t)group;
    e.size = (uint32_t)n;
    if (*key) {
        // Keys come from Ku json.encode(number). Match its decimal point
        // independently of the embedding application or the user's locale.
        char *end;
#ifdef _WIN32
        if (!job->numeric) job->numeric = _create_locale(LC_NUMERIC, "C");
        if (!job->numeric) return 2;
        e.key = _strtod_l(key, &end, job->numeric);
#else
        if (!job->numeric) job->numeric = newlocale(LC_NUMERIC_MASK,"C",(locale_t)0);
        if (!job->numeric) return 2;
        e.key = strtod_l(key, &end, job->numeric);
#endif
        if (*end || !isfinite(e.key)) return 1;
    } else e.missing = 1;
    if (!reserve(sizeof(e) + n + (job->order ? n : 0))) return 3;
    if (job->order && fwrite(text, 1, n, job->order) != n) return 5;
    if (!job->items) {
        job->items = malloc(ROWS * sizeof(*job->items));
        job->arena = malloc(BYTES);
    }
    if (!job->items || !job->arena) return 2;
    if (job->count == ROWS || n > BYTES - job->used) {
        int rc = spill();
        if (rc) return rc;
    }
    e.offset = (uint32_t)job->used;
    memcpy(job->arena+job->used, text, n);
    job->used += n;
    job->items[job->count++] = e;
    return 0;
}

static int before(const Run *a, const Run *b) {
    int cmp = key_order(&a->head, &b->head);
    // Every row in an earlier run precedes all ties in later runs.
    return cmp ? cmp < 0 : a->id < b->id;
}

static void sift(size_t i) {
    while (i < job->queued/2) {
        size_t k = i*2+1;
        if (k+1 < job->queued && before(job->queue[k+1], job->queue[k])) ++k;
        if (!before(job->queue[k], job->queue[i])) break;
        Run *swap = job->queue[i];
        job->queue[i] = job->queue[k];
        job->queue[k] = swap;
        i = k;
    }
}

static int fetch(Run *r) {
    return fread(&r->head, sizeof(Entry), 1, r->file) == 1 &&
        r->head.size && r->head.size <= PAYLOAD;
}

int ku_tape_reset(int mode) {
    if (!job || job->phase > ORIGINAL || mode < 0 || mode > 2) return 1;
    if (!mode) {
        if (!job->order) return 1;
        if (job->phase == FILL && fflush(job->order)) return 5;
        if (fseek(job->order, 0, SEEK_SET)) return 5;
        job->phase = ORIGINAL;
        return 0;
    }
    int rc = spill();
    if (rc) return rc;
    free(job->items); job->items = NULL;
    free(job->arena); job->arena = NULL;
    for (size_t i = 0; i < job->nruns; ++i) {
        Run *r = &job->runs[i];
        if (!fetch(r)) return 5;
        job->queue[job->queued++] = r;
    }
    for (size_t i = job->queued/2; i; ) sift(--i);
    job->phase = mode == 2 ? COMMA : SORTED;
    job->first = 1;
    return 0;
}

char *ku_tape_next(int hint) {
    if (!job || !job->phase || hint != 65536) return NULL;
    size_t used = 0, cap = (size_t)hint;
    if (job->queued && job->queue[0]->head.size > cap)
        cap = job->queue[0]->head.size;
    if (job->phase == COMMA && !job->first && cap < PAYLOAD)
        ++cap;
    char *out = malloc(cap+1);
    if (!out) return NULL;
    if (job->phase == ORIGINAL) {
        while (used + NUMBER_WIRE <= cap) {
            if (!fgets(out+used, NUMBER_WIRE+1, job->order)) {
                if (ferror(job->order)) goto error;
                break;
            }
            size_t n = strlen(out+used);
            if (!n || out[used+n-1] != '\n') goto error;
            used += n;
        }
    } else {
        while (job->queued) {
            Run *r = job->queue[0];
            size_t n = r->head.size;
            int prefix = job->phase == COMMA && !job->first;
            // A row can fill the entire bridge payload. Send its separator
            // alone, leaving the heap and file cursor on this same record.
            if (prefix && n == PAYLOAD && !used) {
                out[used++] = ',';
                job->first = 1;
                break;
            }
            if (used + prefix + n > cap) break;
            if (prefix) out[used++] = ',';
            job->first = 0;
            if (fread(out+used, 1, n, r->file) != n) goto error;
            used += n;
            if (--r->left) {
                if (!fetch(r)) goto error;
            } else job->queue[0] = job->queue[--job->queued];
            sift(0);
        }
    }
    out[used] = 0;
    return out;
error:
    free(out);
    return NULL;
}

void ku_tape_release(char *text) { free(text); }

int ku_tape_stage(const char *text) {
    if (!job || !text) return 1;
    size_t n = strlen(text);
    if (!reserve(n)) return 3;
    return fwrite(text, 1, n, job->output) == n ? 0 : 5;
}

static int copy_output(FILE *dest) {
    char chunk[32768];
    size_t n;
    while ((n=fread(chunk,1,sizeof(chunk),job->output)) != 0)
        if (fwrite(chunk,1,n,dest) != n) return 0;
    return !ferror(job->output) && fflush(dest) == 0;
}

static int publish(const char *path) {
    if (!path || fflush(job->output) || fseek(job->output, 0, SEEK_SET)) return 5;
    if (!*path) {
#ifdef _WIN32
        if (_setmode(_fileno(stdout), _O_BINARY) == -1) return 5;
#endif
        return copy_output(stdout) ? 0 : 5;
    }
#ifdef _WIN32
    wchar_t name[32768];
    int len = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, name, 32768);
    if (len < 5 || !wcschr(L"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz", name[0])
        || name[1] != L':' || (name[2] != L'\\' && name[2] != L'/') || wcschr(name+2,L':')) return 4;
    HANDLE f = CreateFileW(name, GENERIC_WRITE | DELETE, 0, NULL,
        CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    if (f == INVALID_HANDLE_VALUE) return 4;
    FILE_DISPOSITION_INFO disp = {TRUE};
    if (!SetFileInformationByHandle(f, FileDispositionInfo, &disp, sizeof(disp))) {
        CloseHandle(f); DeleteFileW(name); return 4;
    }
    int fd = _open_osfhandle((intptr_t)f, _O_WRONLY | _O_BINARY | _O_NOINHERIT);
    if (fd < 0) { CloseHandle(f); return 5; }
    FILE *dest = _fdopen(fd, "wb");
    if (!dest) { _close(fd); return 5; }
    disp.DeleteFile = FALSE;
    int ok = copy_output(dest) && FlushFileBuffers(f) &&
        SetFileInformationByHandle(f, FileDispositionInfo, &disp, sizeof(disp));
    return fclose(dest) == 0 && ok ? 0 : 5;
#else
    if (*path != '/' || path[1] == '/' || strlen(path)>32768) return 4;
    size_t n = strlen(path)+sizeof(".ku-XXXXXX");
    char *name = malloc(n);
    if (!name) return 2;
    snprintf(name,n,"%s.ku-XXXXXX",path);
    // Only final publication creates a named file. Defer interactive
    // cancellation until that name has been removed. Link never replaces.
    sigset_t signals, prev, pending;
    sigemptyset(&signals);
    sigaddset(&signals,SIGINT);
    sigaddset(&signals,SIGTERM);
    sigaddset(&signals,SIGHUP);
    if (sigprocmask(SIG_BLOCK,&signals,&prev)) { free(name); return 5; }
    int rc = 4, fd = mkstemp(name);
    if (fd >= 0) {
        FILE *dest = fdopen(fd,"wb");
        if (dest) {
            int ok = copy_output(dest) && fsync(fd)==0;
            if (fclose(dest)) ok = 0;
            if (ok && !sigpending(&pending) && !sigismember(&pending,SIGINT)
                && !sigismember(&pending,SIGTERM) && !sigismember(&pending,SIGHUP))
                rc = link(name,path) ? 4 : 0;
            else rc = 5;
        } else close(fd);
        if (unlink(name)) rc = 5;
    }
    free(name);
    if (sigprocmask(SIG_SETMASK,&prev,NULL)) return 5;
    return rc;
#endif
}

int ku_tape_close(int commit, const char *path) {
    if (!job) return commit ? 1 : 0;
    int rc = commit ? publish(path) : 0;
    if (job->output && fclose(job->output) && !rc) rc = 5;
    if (job->order && fclose(job->order) && !rc) rc = 5;
    for (size_t i = 0; i < job->nruns; i++)
        if (fclose(job->runs[i].file) && !rc) rc = 5;
    free(job->arena);
    free(job->items);
#ifdef _WIN32
    if (job->numeric) _free_locale(job->numeric);
#else
    if (job->numeric) freelocale(job->numeric);
#endif
    free(job);
    job = NULL;
    return rc;
}
