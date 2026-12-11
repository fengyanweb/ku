#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#include <windows.h>
#include <bcrypt.h>
#include <stdio.h>
#include <wchar.h>

#define JS_PATH_LIMIT 32768u
#define JS_WIDE_LITERAL(value) L##value
#define JS_WIDE(value) JS_WIDE_LITERAL(value)

typedef struct {
    HANDLE pipe;
    HANDLE event;
    HANDLE job;
    HANDLE process;
    DWORD pid;
} JsWindowsChannel;

typedef JsWindowsChannel *JsChannel;

static bool path_separator(wchar_t unit) { return unit == L'\\' || unit == L'/'; }

static bool absolute_path(const wchar_t *path, size_t length) {
    return length >= 3 && ((path[1] == L':' && path_separator(path[2])) ||
                          (path_separator(path[0]) && path_separator(path[1])));
}

static bool executable(const wchar_t *path) {
    const wchar_t *extension = wcsrchr(path, L'.');
    DWORD type = 0;
    return extension && CompareStringOrdinal(extension, -1, L".exe", -1, TRUE) == CSTR_EQUAL &&
           GetBinaryTypeW(path, &type) && type == SCS_64BIT_BINARY;
}

static bool find_node(wchar_t path[JS_PATH_LIMIT]) {
    SetLastError(ERROR_SUCCESS);
    DWORD length = GetEnvironmentVariableW(L"KU_INTEROP_NODE", path, JS_PATH_LIMIT);
    if (length || GetLastError() != ERROR_ENVVAR_NOT_FOUND) {
        return length < JS_PATH_LIMIT && absolute_path(path, length) && executable(path);
    }
    DWORD capacity = GetEnvironmentVariableW(L"PATH", NULL, 0);
    if (!capacity || capacity > JS_PATH_LIMIT) return false;
    wchar_t *search = malloc((size_t)capacity * sizeof(*search));
    if (!search) return false;
    length = GetEnvironmentVariableW(L"PATH", search, capacity);
    bool found = false;
    if (length && length < capacity) {
        /* Match Windows PATH lists, including quoted directories with spaces. */
        const wchar_t *entry = search;
        for (;;) {
            const wchar_t *end = entry;
            bool quoted = false;
            while (*end && (*end != L';' || quoted)) {
                if (*end == L'"') quoted = !quoted;
                ++end;
            }
            size_t used = 0;
            for (const wchar_t *p = entry; p < end; ++p) {
                if (*p != L'"') path[used++] = *p;
            }
            const wchar_t leaf[] = L"\\node.exe";
            if (absolute_path(path, used) && used + sizeof(leaf) / sizeof(*leaf) <= JS_PATH_LIMIT) {
                memcpy(path + used, leaf, sizeof(leaf));
                if (executable(path)) { found = true; break; }
            }
            if (!*end) break;
            entry = end + 1;
        }
    }
    free(search);
    return found;
}

static bool file_next_to_bridge(wchar_t output[JS_PATH_LIMIT], const wchar_t *leaf) {
    HMODULE owner;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                           GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                           (LPCWSTR)(const void *)&file_next_to_bridge, &owner)) return false;
    DWORD length = GetModuleFileNameW(owner, output, JS_PATH_LIMIT);
    if (!length || length >= JS_PATH_LIMIT || !absolute_path(output, length)) return false;
    /* Node's CLI main-module resolver cannot realpath a verbatim drive path.
       Convert only the JavaScript argv paths, after Windows has located the DLL. */
    if (length >= 4 && wmemcmp(output, L"\\\\?\\", 4) == 0) {
        if (length >= 8 && CompareStringOrdinal(output + 4, 4, L"UNC\\", 4, TRUE) == CSTR_EQUAL) {
            memmove(output + 2, output + 8, (length - 7) * sizeof(*output));
            length -= 6;
        } else if (length >= 7 && output[5] == L':' && path_separator(output[6])) {
            memmove(output, output + 4, (length - 3) * sizeof(*output));
            length -= 4;
        } else {
            return false;
        }
    }
    while (length && !path_separator(output[length - 1])) --length;
    size_t suffix = wcslen(leaf);
    if (!length || suffix >= JS_PATH_LIMIT - length) return false;
    for (size_t index = 0; index <= suffix; ++index) {
        output[length + index] = leaf[index] == L'/' ? L'\\' : leaf[index];
    }
    return true;
}

static int64_t clock_ms(void) { return (int64_t)GetTickCount64(); }

static DWORD remaining_ms(int64_t deadline) {
    int64_t now = clock_ms();
    return now >= deadline ? 0 : (DWORD)(deadline - now);
}

static bool finish_pending(JsChannel channel, OVERLAPPED *operation, DWORD *count,
                           int64_t deadline) {
    HANDLE wake[] = {channel->event, channel->process};
    DWORD signal = WaitForMultipleObjects(2, wake, FALSE, remaining_ms(deadline));
    if ((signal == WAIT_OBJECT_0 || signal == WAIT_OBJECT_0 + 1) &&
        GetOverlappedResult(channel->pipe, operation, count, FALSE)) return true;
    DWORD error = signal == WAIT_TIMEOUT ? ERROR_TIMEOUT : GetLastError();
    /* Keep the stack record and caller buffer alive until NPFS finishes cancellation. */
    CancelIoEx(channel->pipe, operation);
    GetOverlappedResult(channel->pipe, operation, count, TRUE);
    SetLastError(error);
    return false;
}

static bool channel_io(JsChannel channel, void *buffer, size_t length, bool sending,
                       int64_t deadline) {
    uint8_t *next = buffer;
    while (length) {
        if (!remaining_ms(deadline)) return false;
        OVERLAPPED operation = {0};
        operation.hEvent = channel->event;
        DWORD amount = (DWORD)(length > 65536 ? 65536 : length);
        DWORD count = 0;
        BOOL done = sending ? WriteFile(channel->pipe, next, amount, &count, &operation)
                            : ReadFile(channel->pipe, next, amount, &count, &operation);
        if (!done && (GetLastError() != ERROR_IO_PENDING ||
                      !finish_pending(channel, &operation, &count, deadline))) return false;
        if (!count || count > amount) {
            SetLastError(ERROR_INVALID_DATA);
            return false;
        }
        next += count;
        length -= count;
    }
    return true;
}

static bool connect_node(JsChannel channel, int64_t deadline) {
    if (!remaining_ms(deadline)) return false;
    OVERLAPPED operation = {0};
    operation.hEvent = channel->event;
    if (!ConnectNamedPipe(channel->pipe, &operation)) {
        DWORD error = GetLastError();
        DWORD ignored = 0;
        if (error != ERROR_PIPE_CONNECTED && (error != ERROR_IO_PENDING ||
            !finish_pending(channel, &operation, &ignored, deadline))) return false;
    }
    ULONG client = 0;
    /* A guessed pipe name cannot cause transfer to a process other than our Node. */
    if (!GetNamedPipeClientProcessId(channel->pipe, &client)) return false;
    if (client == channel->pid) return true;
    SetLastError(ERROR_ACCESS_DENIED);
    return false;
}

static bool open_channel(JsChannel channel, wchar_t name[64]) {
    uint8_t nonce[16];
    if (BCryptGenRandom(NULL, nonce, sizeof(nonce), BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) return false;
    const wchar_t prefix[] = L"\\\\.\\pipe\\ku-js-";
    const wchar_t hex[] = L"0123456789abcdef";
    memcpy(name, prefix, sizeof(prefix));
    size_t offset = sizeof(prefix) / sizeof(*prefix) - 1;
    for (size_t index = 0; index < sizeof(nonce); ++index) {
        name[offset++] = hex[nonce[index] >> 4];
        name[offset++] = hex[nonce[index] & 15];
    }
    name[offset] = L'\0';
    HANDLE pipe = CreateNamedPipeW(name,
        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
        1, 65536, 65536, 0, NULL);
    if (pipe == INVALID_HANDLE_VALUE) return false;
    channel->pipe = pipe;
    channel->event = CreateEventW(NULL, TRUE, FALSE, NULL);
    return channel->event != NULL;
}

/* Quote the Windows argv rules rather than passing the module or operation to a shell. */
static bool append_argument(wchar_t **next, const wchar_t *limit, const wchar_t *value,
                            bool first) {
    if (limit - *next < 3) return false;
    if (!first) *(*next)++ = L' ';
    *(*next)++ = L'"';
    for (;;) {
        size_t slashes = 0;
        while (*value == L'\\') { ++slashes; ++value; }
        if (*value == L'"' || !*value) slashes = 2 * slashes + (*value == L'"');
        if ((size_t)(limit - *next) <= slashes + 1) return false;
        while (slashes--) *(*next)++ = L'\\';
        if (!*value) break;
        *(*next)++ = *value++;
    }
    *(*next)++ = L'"';
    **next = L'\0';
    return true;
}

static bool launch_node(JsChannel channel, const wchar_t *node, wchar_t *command) {
    /* Node's Windows startup needs SystemRoot, including for OS crypto. Get it
       from Win32 without inheriting the caller's environment or Node options. */
    enum { root_prefix = sizeof(L"SystemRoot=") / sizeof(wchar_t) - 1 };
    wchar_t runtime_env[root_prefix + MAX_PATH + 1] = L"SystemRoot=";
    DWORD root_size = GetSystemWindowsDirectoryW(runtime_env + root_prefix, MAX_PATH);
    if (!root_size || root_size >= MAX_PATH) return false;

    SECURITY_ATTRIBUTES inherit = {sizeof(inherit), NULL, TRUE};
    HANDLE silence = CreateFileW(L"NUL", GENERIC_READ | GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE, &inherit, OPEN_EXISTING, 0, NULL);
    if (silence == INVALID_HANDLE_VALUE) return false;

    STARTUPINFOEXW startup = {0};
    startup.StartupInfo.cb = sizeof(startup);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = silence;
    startup.StartupInfo.hStdOutput = silence;
    startup.StartupInfo.hStdError = silence;
    SIZE_T bytes = 0;
    InitializeProcThreadAttributeList(NULL, 2, 0, &bytes);
    startup.lpAttributeList = bytes ? malloc(bytes) : NULL;
    bool initialized = startup.lpAttributeList &&
        InitializeProcThreadAttributeList(startup.lpAttributeList, 2, 0, &bytes);
    PROCESS_INFORMATION child = {0};
    /* Attach the job during creation so even a killed host cannot leave a worker behind. */
    bool launched = initialized &&
        UpdateProcThreadAttribute(startup.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                                  &silence, sizeof(silence), NULL, NULL) &&
        UpdateProcThreadAttribute(startup.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                                  &channel->job, sizeof(channel->job), NULL, NULL) &&
        CreateProcessW(node, command, NULL, NULL, TRUE,
                       EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
                       runtime_env, NULL, &startup.StartupInfo, &child);
    if (initialized) DeleteProcThreadAttributeList(startup.lpAttributeList);
    free(startup.lpAttributeList);
    CloseHandle(silence);
    if (!launched) return false;
    channel->process = child.hProcess;
    channel->pid = child.dwProcessId;
    CloseHandle(child.hThread);
    return true;
}

static bool start_node(JsChannel channel, const wchar_t *node, const wchar_t *worker,
                       const wchar_t *module, const char *operation) {
    wchar_t name[64], export_name[201];
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, operation, -1, export_name, 201) ||
        !open_channel(channel, name)) return false;
    channel->job = CreateJobObjectW(NULL, NULL);
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits = {0};
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if (!channel->job || !SetInformationJobObject(channel->job, JobObjectExtendedLimitInformation,
                                                   &limits, sizeof(limits))) return false;
    wchar_t *command = malloc(JS_PATH_LIMIT * sizeof(*command));
    if (!command) return false;
    wchar_t *next = command;
    const wchar_t *limit = command + JS_PATH_LIMIT;
    bool started = append_argument(&next, limit, node, true) &&
                   append_argument(&next, limit, worker, false) &&
                   append_argument(&next, limit, module, false) &&
                   append_argument(&next, limit, export_name, false) &&
                   append_argument(&next, limit, name, false) &&
                   launch_node(channel, node, command);
    free(command);
    return started;
}

static bool node_exited(JsChannel channel, int64_t deadline) {
    DWORD code = 0;
    return WaitForSingleObject(channel->process, remaining_ms(deadline)) == WAIT_OBJECT_0 &&
           GetExitCodeProcess(channel->process, &code) && code == 0;
}

static void close_node(JsChannel channel) {
    if (channel->job) CloseHandle(channel->job);
    if (channel->process) {
        /* Kill-on-close terminates any remaining child, including after failed handshake. */
        WaitForSingleObject(channel->process, 1000);
        CloseHandle(channel->process);
    }
    if (channel->pipe) CloseHandle(channel->pipe);
    if (channel->event) CloseHandle(channel->event);
}
