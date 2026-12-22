#ifndef KU_BOOTSTRAP_FS_MUTATION_H
#define KU_BOOTSTRAP_FS_MUTATION_H

#include <limits.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#include <wchar.h>
#else
#include <errno.h>
#include <sys/stat.h>
#endif

/* Match the linked projection and null! carriers, not fs.read's tagged
 * KuResult_str. These aliases are local to each provider translation unit. */
typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct { bool ok; uint8_t value; KuBootstrapError error; } KuBootstrapResultNull;

typedef KuProjectionString KuString;
typedef KuBootstrapError KuError;
typedef KuBootstrapResultNull KuResult_null;
enum { KU_STRING_STATIC = 0, KU_STRING_OWNED = 1 };

static KuString ku_string_static(const uint8_t *bytes, size_t n) {
    return (KuString){(uint8_t *)bytes, n, 0, KU_STRING_STATIC};
}

static KuError ku_error_make(KuString domain, KuString code, KuString message) {
    return (KuError){domain, code, message};
}

#include "c_fs_common.c"
/* Like fs.read, this include is bound to the executable-relative locator
 * for build and retains working-directory resolution for emit-c. */
#include "c_fs_current_directory.c"

static KuFsNativeChar *ku_fs_native_path(KuString path, KuError *error,
                                        const char *code, const char *message) {
    (void)ku_fs_release; /* unused in the current-directory conversion */
    return ku_fs_native_path_with_allocator(path, error, code, message, NULL);
}

#endif
