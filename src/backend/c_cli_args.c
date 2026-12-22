/* The process vectors remain owned by its startup runtime. Never expose
 * program name or narrow, codepage-dependent Windows CRT strings. */
#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <shellapi.h>
#if defined(_MSC_VER)
#pragma comment(lib, "shell32.lib")
#endif
#else
static int __ku_cli_argc;
static char **__ku_cli_argv;
#endif

static KuResult_array_str __ku_cli_error(const char *code, const char *message) {
  return (KuResult_array_str){false, {0}, ku_error_make(
      ku_string_static((const uint8_t*)"cli", 3),
      ku_string_static((const uint8_t*)code, strlen(code)),
      ku_string_static((const uint8_t*)message, strlen(message)))};
}

static KuResult_array_str __ku_cli_args(void) {
  if (__ku_handler_deadline)
    return __ku_cli_error("unavailable", "read cli.args() in synchronous CLI setup");
#if defined(_WIN32)
  int count = 0;
  wchar_t **args = CommandLineToArgvW(GetCommandLineW(), &count);
  if (!args) return __ku_cli_error("argv_failed", "could not obtain program arguments");
#else
  int count = __ku_cli_argc;
  char **args = __ku_cli_argv;
#endif
  KuArray_str result = {0};
  size_t n = count > 1 ? (size_t)(count - 1) : 0;
  int status = 0;
  if (n) {
    result.data = (KuString*)calloc(n, sizeof(KuString));
    if (result.data) result.capacity = n;
    else status = 1;
  }
  for (size_t i = 0; !status && i < n; ++i) {
#if defined(_WIN32)
    int bytes = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, args[i+1], -1, NULL, 0, NULL, NULL);
    if (bytes <= 0) { status = 2; break; }
    uint8_t *s = (uint8_t*)malloc((size_t)bytes);
    if (!s) { status = 1; break; }
    if (WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, args[i+1], -1, (char*)s, bytes,
                            NULL, NULL) != bytes) {
      free(s); status = 2; break;
    }
    result.data[result.len++] = (KuString){s, (size_t)bytes - 1, (size_t)bytes, KU_STRING_OWNED};
#else
    const uint8_t *s = (const uint8_t*)args[i+1];
    size_t len = strlen(args[i+1]);
    if (!ku_fs_utf8_valid(s, len)) { status = 2; break; }
    /* C guarantees argv storage until program termination. Ku has no in-place
     * writes to KU_STRING_STATIC values, including through concatenation. */
    result.data[result.len++] = ku_string_static(s, len);
#endif
  }
#if defined(_WIN32)
  LocalFree(args);
#endif
  if (status) {
    ku_array_drop_str(&result);
    return status == 1
      ? __ku_cli_error("allocation_failed", "could not allocate program arguments")
      : __ku_cli_error("invalid_utf8", "program argument is not valid UTF-8");
  }
  return (KuResult_array_str){true, result, {0}};
}
