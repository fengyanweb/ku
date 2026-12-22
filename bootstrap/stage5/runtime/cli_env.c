/* Synchronous CLI programs only. No argument capture or filesystem locator. */
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct {
    bool ok;
    KuProjectionString value;
    KuBootstrapError error;
} KuBootstrapResult_KuProjectionString;
typedef KuProjectionString KuString;
typedef KuBootstrapError KuError;
typedef KuBootstrapResult_KuProjectionString KuResult_str;
enum { KU_STRING_STATIC = 0, KU_STRING_OWNED = 1 };

static KuString ku_string_static(const uint8_t *data, size_t len) {
    return (KuString){(uint8_t *)data, len, 0, KU_STRING_STATIC};
}

static KuError ku_error_make(KuString domain, KuString code, KuString message) {
    return (KuError){domain, code, message};
}

/* cli.env uses the production byte and name validators. */
#include "c_fs_common.c"

/* As with cli.args, reject calls outside the program's entry thread. */
static _Thread_local bool ku_cli_env_ready;
#define __ku_handler_deadline (!ku_cli_env_ready)
#include "c_cli_env.c"
#undef __ku_handler_deadline

int KuBootstrapCliEnvStart(void) {
    if (ku_cli_env_ready) return 0;
    ku_cli_env_ready = true;
    return 1;
}

KuBootstrapResult_KuProjectionString KuBootstrapCliEnv(const KuProjectionString *key) {
    (void)ku_fs_allocate;
    (void)ku_fs_release;
    (void)ku_fs_set_error;
    return ku_cli_env(*key);
}
