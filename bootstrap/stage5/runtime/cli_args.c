/* Stage5 synchronous programs have exactly one generated process entry.
 * No embedding process arguments are exposed before that entry runs. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { size_t len; KuProjectionString *data; size_t capacity; } KuGuardStringArray;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct {
    bool ok;
    KuGuardStringArray value;
    KuBootstrapError error;
} KuBootstrapResultStringArray;

typedef KuProjectionString KuString;
typedef KuGuardStringArray KuArray_str;
typedef KuBootstrapResultStringArray KuResult_array_str;
enum { KU_STRING_STATIC = 0, KU_STRING_OWNED = 1 };

static KuString ku_string_static(const uint8_t *data, size_t len) {
    return (KuString){(uint8_t *)data, len, 0, KU_STRING_STATIC};
}

static KuBootstrapError ku_error_make(KuString domain, KuString code, KuString message) {
    return (KuBootstrapError){domain, code, message};
}

static void ku_array_drop_str(KuArray_str *array) {
    for (size_t i = 0; i < array->len; ++i) {
        if (array->data[i].storage == KU_STRING_OWNED) free(array->data[i].ptr);
    }
    free(array->data);
    *array = (KuArray_str){0};
}

#ifndef _WIN32
#include "cli_utf8.h"
#endif

/* Map the shared backend's synchronous-context check onto the generated
 * entry thread. Calls from other threads or before startup stay unavailable. */
static _Thread_local bool ku_cli_ready;
#define __ku_handler_deadline (!ku_cli_ready)
#include "c_cli_args.c"
#undef __ku_handler_deadline

int KuBootstrapCliStart(int argc, char **argv) {
    if (ku_cli_ready || argc < 0 || (argc && !argv)) return 0;
#ifndef _WIN32
    for (int i = 0; i < argc; ++i) {
        if (!argv[i]) return 0;
    }
    __ku_cli_argc = argc;
    __ku_cli_argv = argv;
#endif
    ku_cli_ready = true;
    return 1;
}

KuBootstrapResultStringArray KuBootstrapCliArgs(void) {
    return __ku_cli_args();
}
