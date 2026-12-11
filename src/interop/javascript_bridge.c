#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#ifndef _DARWIN_C_SOURCE
#define _DARWIN_C_SOURCE
#endif

#include "ku_interop_abi.h"
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#define PAYLOAD_LIMIT (16u * 1024u * 1024u)
#define TIMEOUT_MS 5000

#ifdef _WIN32
#include "javascript_windows.h"
#else
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define CHANNEL_FD 3
typedef int JsChannel;

static bool executable(const char *path) {
    struct stat info;
    return stat(path, &info) == 0 && S_ISREG(info.st_mode) && access(path, X_OK) == 0;
}

static bool find_node(char path[PATH_MAX]) {
    const char *override = getenv("KU_INTEROP_NODE");
    if (override) {
        size_t length = strnlen(override, PATH_MAX);
        if (override[0] != '/' || length >= PATH_MAX || !executable(override)) return false;
        memcpy(path, override, length + 1);
        return true;
    }
    const char *entry = getenv("PATH");
    if (!entry) return false;
    for (;;) {
        const char *end = strchr(entry, ':');
        size_t length = end ? (size_t)(end - entry) : strlen(entry);
        if (length && entry[0] == '/' && length < PATH_MAX - sizeof("/node")) {
            memcpy(path, entry, length);
            memcpy(path + length, "/node", sizeof("/node"));
            if (executable(path)) return true;
        }
        if (!end) return false;
        entry = end + 1;
    }
}

static bool file_next_to_bridge(char output[PATH_MAX], const char *leaf) {
    Dl_info info;
    if (!dladdr((const void *)&file_next_to_bridge, &info) ||
        !info.dli_fname || info.dli_fname[0] != '/') return false;
    const char *separator = strrchr(info.dli_fname, '/');
    if (!separator) return false;
    size_t prefix = (size_t)(separator - info.dli_fname) + 1;
    size_t length = strlen(leaf);
    if (prefix >= PATH_MAX || length >= PATH_MAX - prefix) return false;
    memcpy(output, info.dli_fname, prefix);
    memcpy(output + prefix, leaf, length + 1);
    return true;
}

static int64_t clock_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now)) return -1;
    return (int64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static int remaining_ms(int64_t deadline) {
    int64_t now = clock_ms();
    if (now < 0 || now >= deadline) return 0;
    return (int)(deadline - now);
}

static bool channel_io(
    JsChannel fd, void *buffer, size_t length, bool sending, int64_t deadline
) {
    uint8_t *next = buffer;
    while (length) {
        int remaining = remaining_ms(deadline);
        if (!remaining) return false;
        ssize_t count;
        if (sending) {
#ifdef MSG_NOSIGNAL
            count = send(fd, next, length, MSG_NOSIGNAL);
#else
            count = send(fd, next, length, 0);
#endif
        } else {
            count = recv(fd, next, length, 0);
        }
        if (count > 0) {
            next += count;
            length -= (size_t)count;
            continue;
        }
        if (!count) return false;
        if (errno == EINTR) continue;
        if (errno != EAGAIN && errno != EWOULDBLOCK) return false;
        struct pollfd pending = {fd, sending ? POLLOUT : POLLIN, 0};
        if (poll(&pending, 1, remaining) < 0 && errno != EINTR) return false;
    }
    return true;
}
#endif

static int fail(KuInteropValue *result, const char *message) {
    size_t length = strlen(message);
    uint8_t *copy = malloc(length);
    if (copy) memcpy(copy, message, length);
    *result = (KuInteropValue){KU_INTEROP_STR, 0, 0, copy, copy ? length : 0};
    return 1;
}

static void write_u64(uint8_t out[8], uint64_t value) {
    for (size_t index = 0; index < 8; ++index) {
        out[index] = (uint8_t)value;
        value >>= 8;
    }
}

static uint64_t read_u64(const uint8_t in[8]) {
    uint64_t value = 0;
    for (size_t index = 8; index > 0; --index) value = (value << 8) | in[index - 1];
    return value;
}

static bool validate_args(const KuInteropValue *args, size_t count) {
    if (count > 32 || (count && !args)) return false;
    size_t bytes = 0;
    for (size_t index = 0; index < count; ++index) {
        const KuInteropValue *value = &args[index];
        if (value->reserved || value->tag > KU_INTEROP_BOOL) return false;
        if (value->tag != KU_INTEROP_STR) continue;
        if (value->length > PAYLOAD_LIMIT - bytes || (value->length && !value->data))
            return false;
        bytes += value->length;
    }
    return true;
}

static bool send_arguments(
    JsChannel fd, const KuInteropValue *args, size_t count, int64_t deadline
) {
    uint8_t argument_count = (uint8_t)count;
    if (!channel_io(fd, &argument_count, 1, true, deadline)) return false;
    for (size_t index = 0; index < count; ++index) {
        const KuInteropValue *value = &args[index];
        uint8_t field[9] = {(uint8_t)value->tag};
        write_u64(field + 1, value->tag == KU_INTEROP_STR
            ? value->length : (uint64_t)value->integer);
        if (!channel_io(fd, field, sizeof(field), true, deadline)) return false;
        if (value->tag == KU_INTEROP_STR &&
            !channel_io(fd, (void *)value->data, value->length, true, deadline)) return false;
    }
    return true;
}

static bool get_response(
    JsChannel fd, int64_t deadline, int *status, KuInteropValue *result
) {
    uint8_t field[10];
    if (!channel_io(fd, field, sizeof(field), false, deadline)) return false;
    uint8_t tag = field[1];
    uint64_t value = read_u64(field + 2);
    if (field[0] > 1 || tag > KU_INTEROP_BOOL ||
        (field[0] && tag != KU_INTEROP_STR)) return false;
    *status = field[0];
    result->tag = tag;
    if (tag == KU_INTEROP_STR) {
        if (value > PAYLOAD_LIMIT) return false;
        result->length = (size_t)value;
        if (!result->length) return true;
        uint8_t *data = malloc(result->length);
        if (!data) return false;
        result->data = data;
        return channel_io(fd, data, result->length, false, deadline);
    }
    if ((tag == KU_INTEROP_NULL && value != 0) ||
        (tag == KU_INTEROP_BOOL && value > 1)) return false;
    memcpy(&result->integer, &value, sizeof(value));
    return true;
}

#ifndef _WIN32
static bool open_channel(int pair[2]) {
    int raw[2];
#ifdef SOCK_CLOEXEC
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, raw) != 0) return false;
#else
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, raw) != 0) return false;
#endif
    /* Keep the source descriptors outside the fixed child standard/IPC range. */
    pair[0] = fcntl(raw[0], F_DUPFD_CLOEXEC, CHANNEL_FD + 1);
    pair[1] = fcntl(raw[1], F_DUPFD_CLOEXEC, CHANNEL_FD + 1);
    close(raw[0]);
    close(raw[1]);
    if (pair[0] < 0 || pair[1] < 0) goto failed;
    int flags = fcntl(pair[0], F_GETFL);
    if (flags < 0 || fcntl(pair[0], F_SETFL, flags | O_NONBLOCK)) goto failed;
#ifdef SO_NOSIGPIPE
    int enable = 1;
    if (setsockopt(pair[0], SOL_SOCKET, SO_NOSIGPIPE, &enable, sizeof(enable))) goto failed;
#endif
    return true;
failed:
    if (pair[0] >= 0) close(pair[0]);
    if (pair[1] >= 0) close(pair[1]);
    return false;
}

static bool start_node(
    pid_t *pid, int channel, char *node, char *worker, char *module, const char *operation
) {
    posix_spawn_file_actions_t files;
    posix_spawnattr_t attrs;
    if (posix_spawn_file_actions_init(&files)) return false;
    if (posix_spawnattr_init(&attrs)) {
        posix_spawn_file_actions_destroy(&files);
        return false;
    }
    short flags = POSIX_SPAWN_SETPGROUP;
#ifdef POSIX_SPAWN_CLOEXEC_DEFAULT
    flags |= POSIX_SPAWN_CLOEXEC_DEFAULT;
#endif
    int error = posix_spawnattr_setpgroup(&attrs, 0);
    if (!error) error = posix_spawnattr_setflags(&attrs, flags);
    for (int fd = STDIN_FILENO; fd <= STDERR_FILENO && !error; ++fd)
        error = posix_spawn_file_actions_addopen(
            &files, fd, "/dev/null", fd == STDIN_FILENO ? O_RDONLY : O_WRONLY, 0);
    if (!error) error = posix_spawn_file_actions_adddup2(&files, channel, CHANNEL_FD);
#if defined(__linux__) && defined(__GLIBC_PREREQ)
#if __GLIBC_PREREQ(2, 34)
    if (!error) error = posix_spawn_file_actions_addclosefrom_np(&files, CHANNEL_FD + 1);
#else
#error "The JavaScript companion requires glibc 2.34 or later on Linux"
#endif
#elif !defined(POSIX_SPAWN_CLOEXEC_DEFAULT)
#error "The JavaScript companion requires child descriptor isolation"
#endif
    if (!error) {
        char *args[] = {node, worker, module, (char *)operation, NULL};
        char *env[] = {NULL};
        error = posix_spawn(pid, node, &files, &attrs, args, env);
    }
    posix_spawnattr_destroy(&attrs);
    posix_spawn_file_actions_destroy(&files);
    return error == 0;
}

static bool finish_node(pid_t pid, bool responded, int64_t deadline) {
    int status;
    while (responded && remaining_ms(deadline)) {
        pid_t done = waitpid(pid, &status, WNOHANG);
        if (done == pid) return WIFEXITED(status) && WEXITSTATUS(status) == 0;
        if (done < 0 && errno != EINTR) return false;
        struct timespec delay = {0, 1000000};
        nanosleep(&delay, NULL);
    }
    /* Keep our child unreaped until after signalling its private group. */
    kill(-pid, SIGKILL);
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
    return false;
}
#endif

KU_INTEROP_EXPORT int ku_interop_call_v1(
    const char *operation, const KuInteropValue *args, size_t count, KuInteropValue *result
) {
    *result = (KuInteropValue){0};
    if (!operation || !operation[0] || strnlen(operation, 201) >= 201 ||
        !validate_args(args, count))
        return fail(result, "invalid JavaScript interop operation or arguments");
#ifdef _WIN32
    int status = 1;
    /* Each of the three paths can use long Unicode Windows path syntax. */
    wchar_t *paths = malloc(3 * JS_PATH_LIMIT * sizeof(*paths));
    if (!paths) return fail(result, "could not allocate JavaScript worker paths");
    wchar_t *node = paths;
    wchar_t *worker = paths + JS_PATH_LIMIT;
    wchar_t *module = worker + JS_PATH_LIMIT;
    char detail[144];
    const char *error = NULL;
    if (!find_node(node)) {
        error = "JavaScript interop requires node.exe in an absolute PATH directory or KU_INTEROP_NODE";
    } else if (!file_next_to_bridge(worker, L"javascript_worker.mjs") ||
               !file_next_to_bridge(module, JS_WIDE(KU_JS_MODULE))) {
        error = "could not locate the JavaScript interop module";
    } else {
        JsWindowsChannel channel = {0};
        int64_t deadline = clock_ms() + TIMEOUT_MS;
        const char *phase = NULL;
        SetLastError(ERROR_SUCCESS);
        if (!start_node(&channel, node, worker, module, operation))
            phase = "start";
        else if (!connect_node(&channel, deadline))
            phase = "connect";
        else if (!send_arguments(&channel, args, count, deadline))
            phase = "send arguments";
        else if (!get_response(&channel, deadline, &status, result))
            phase = "receive result";
        else if (!node_exited(&channel, deadline))
            phase = "exit";
        if (phase) {
            if (remaining_ms(deadline)) {
                DWORD native = GetLastError();
                DWORD worker_status = STILL_ACTIVE;
                if (channel.process) GetExitCodeProcess(channel.process, &worker_status);
                snprintf(detail, sizeof(detail),
                         "JavaScript interop worker did not complete %s (Windows status %lu, worker exit %lu)",
                         phase, (unsigned long)native, (unsigned long)worker_status);
                error = detail;
            } else {
                error = "JavaScript interop call timed out";
            }
        }
        close_node(&channel);
    }
    free(paths);
    if (error) {
        ku_interop_free_v1(result);
        return fail(result, error);
    }
    return status;
#else
    char node[PATH_MAX], worker[PATH_MAX], module[PATH_MAX];
    if (!find_node(node))
        return fail(result, "JavaScript interop requires node in an absolute PATH directory or KU_INTEROP_NODE");
    if (!file_next_to_bridge(worker, "javascript_worker.mjs") ||
        !file_next_to_bridge(module, KU_JS_MODULE))
        return fail(result, "could not locate the JavaScript interop module");
    int64_t begin = clock_ms();
    if (begin < 0) return fail(result, "could not read the JavaScript interop deadline");
    int pair[2];
    if (!open_channel(pair)) return fail(result, "could not open the JavaScript interop channel");
    pid_t pid;
    bool launched = start_node(&pid, pair[1], node, worker, module, operation);
    close(pair[1]);
    if (!launched) {
        close(pair[0]);
        return fail(result, "could not start the JavaScript interop worker");
    }
    int status = 1;
    int64_t deadline = begin + TIMEOUT_MS;
    bool responded = send_arguments(pair[0], args, count, deadline)
        && get_response(pair[0], deadline, &status, result);
    close(pair[0]);
    if (!finish_node(pid, responded, deadline)) {
        ku_interop_free_v1(result);
        return fail(result, remaining_ms(deadline) ?
            "JavaScript interop worker stopped without a valid result" :
            "JavaScript interop call timed out");
    }
    return status;
#endif
}

KU_INTEROP_EXPORT void ku_interop_free_v1(KuInteropValue *result) {
    free((void *)result->data);
    *result = (KuInteropValue){0};
}
