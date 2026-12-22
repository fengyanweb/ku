/* POSIX operations absent from the synchronous Ku standard library. The
 * host has no knowledge of Ku modules, compiler flags, JSON or link plans. */
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include "host.h"
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <mach-o/dyld.h>
#include <crt_externs.h>
#define ENVIRON (*_NSGetEnviron())
#else
extern char **environ;
#define ENVIRON environ
#endif

void driver_free(char *value) { free(value); }

char *driver_executable(void) {
#if defined(__APPLE__)
    char buffer[PATH_MAX];
    uint32_t size = sizeof(buffer);
    if (_NSGetExecutablePath(buffer, &size)) return NULL;
    return realpath(buffer, NULL);
#else
    return realpath("/proc/self/exe", NULL);
#endif
}

char *driver_real(const char *path) { return realpath(path, NULL); }

int driver_missing(const char *path) {
    struct stat st;
    return lstat(path, &st) == -1 && errno == ENOENT;
}

int driver_publish(const char *from, const char *to) {
#if defined(__APPLE__)
    return renamex_np(from, to, RENAME_EXCL);
#else
    return renameat2(AT_FDCWD, from, AT_FDCWD, to, RENAME_NOREPLACE);
#endif
}

static int64_t milliseconds(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) return -1;
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* In-place decode to a compact array of NUL-terminated words. The source
 * string passed by the bridge is itself NUL-free. */
static int unpack(char *data, char **argv, size_t capacity) {
    char *end = data + strlen(data), *dest = data;
    size_t count = 0;
    while (data < end) {
        if (count + 1 >= capacity || *data < '0' || *data > '9') return -1;
        char *colon;
        unsigned long len = strtoul(data, &colon, 10);
        if (*colon != ':' || len > (unsigned long)(end - colon - 1)) return -1;
        data = colon + 1;
        argv[count++] = dest;
        memmove(dest, data, len);
        dest[len] = 0;
        dest += len + 1;
        data += len;
    }
    argv[count] = NULL;
    return count && *argv[0] ? 0 : -1;
}

static char *execute(char **argv, const char *cwd, int out, int err, int seconds, int strict) {
    int64_t start = milliseconds();
    if (start < 0 || seconds < 1 || seconds > 120) return strdup("invalid process deadline");
    pid_t pid;
    posix_spawnattr_t attr;
    posix_spawn_file_actions_t actions;
    int rc = posix_spawnattr_init(&attr);
    if (rc) return strdup(strerror(rc));
    rc = posix_spawn_file_actions_init(&actions);
    if (!rc) {
        rc = posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETPGROUP);
        if (!rc) rc = posix_spawnattr_setpgroup(&attr, 0);
#if defined(__APPLE__) && __ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__ >= 260000
        if (!rc) rc = posix_spawn_file_actions_addchdir(&actions, cwd);
#else
        if (!rc) rc = posix_spawn_file_actions_addchdir_np(&actions, cwd);
#endif
        if (!rc) rc = posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0);
        if (!rc && out >= 0) rc = posix_spawn_file_actions_adddup2(&actions, out, 1);
        if (!rc && err >= 0) rc = posix_spawn_file_actions_adddup2(&actions, err, 2);
        if (!rc) rc = posix_spawnp(&pid, argv[0], &actions, &attr, argv, ENVIRON);
        posix_spawn_file_actions_destroy(&actions);
    }
    posix_spawnattr_destroy(&attr);
    if (rc) {
        char message[1024];
        snprintf(message, sizeof(message), "%s: %s", argv[0], strerror(rc));
        return strdup(message);
    }
    int status;
    long pause_ns = 250000;
    for (;;) {
        pid_t waited = waitpid(pid, &status, WNOHANG);
        if (waited == pid) break;
        if (waited < 0 && errno != EINTR) return strdup(strerror(errno));
        int64_t now = milliseconds();
        if (now < start || now - start >= (int64_t)seconds * 1000) {
            kill(-pid, SIGKILL);
            kill(pid, SIGKILL);
            while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
            return strdup("child process timed out");
        }
        nanosleep(&(struct timespec){0, pause_ns}, NULL);
        if (pause_ns < 8000000) pause_ns *= 2;
    }
    if (WIFEXITED(status) && WEXITSTATUS(status) == 0) {
        if (!strict) return strdup("");
        struct stat st;
        if (err < 0 || fstat(err, &st)) return strdup("cannot inspect child diagnostics");
        if (st.st_size == 0) return strdup("");
    }
    if (err >= 0) {
        char *message = malloc(65537);
        if (!message) return NULL;
        ssize_t n = pread(err, message, 65536, 0);
        if (n > 0 && *message) {
            while (n > 1 && message[n - 1] == '\n') --n;
            message[n] = 0;
            return message;
        }
        free(message);
    }
    char message[1024];
    snprintf(message, sizeof(message), "%s exited with status %d",
             out < 0 ? "C compiler" : argv[0],
             WIFEXITED(status) ? WEXITSTATUS(status) : -WTERMSIG(status));
    return strdup(message);
}

char *driver_run(const char *packed, const char *cwd, const char *output, int seconds, int strict) {
    char *argv[1024];
    char *data = strdup(packed);
    char *result = NULL;
    int out = -1, err = -1;
    if (!data || unpack(data, argv, 1024)) goto done;
    if (*output) {
        out = open(output, O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0600);
        if (out < 0) goto done;
        static const char suffix[] = ".err";
        size_t len = strlen(output);
        if (len > SIZE_MAX - sizeof(suffix)) goto done;
        char *path = malloc(len + sizeof(suffix));
        if (!path) goto done;
        memcpy(path, output, len);
        memcpy(path + len, suffix, sizeof(suffix));
        err = open(path, O_CREAT | O_EXCL | O_RDWR | O_CLOEXEC, 0600);
        if (err >= 0) unlink(path);
        free(path);
        if (err < 0) goto done;
    }
    result = execute(argv, cwd, out, err, seconds, strict);
done:
    if (out >= 0) close(out);
    if (err >= 0) close(err);
    free(data);
    return result;
}

char *driver_lines(const char *path, int64_t offset) {
    int fd = open(path, O_RDONLY | O_NOFOLLOW);
    if (fd < 0) return NULL;
    char *data = malloc(1000001);
    ssize_t n = data ? pread(fd, data, 1000000, offset) : -1;
    close(fd);
    if (n > 0) {
        while (n > 0 && data[n - 1] != '\n') --n;
        if (!n || memchr(data, 0, (size_t)n)) n = -1;
    }
    if (n < 0) {
        free(data);
        return NULL;
    }
    data[n] = 0;
    return data;
}

int driver_append(const char *path, const char *data) {
    int fd = open(path, O_WRONLY | O_APPEND | O_NOFOLLOW);
    if (fd < 0) return -1;
    size_t len = strlen(data);
    ssize_t n = write(fd, data, len);
    return close(fd) == 0 && n == (ssize_t)len ? 0 : -1;
}

/* A failed child may leave a symlink. Never follow it. */
int driver_unlink(const char *path) { return unlink(path); }
