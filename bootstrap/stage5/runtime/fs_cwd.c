#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <unistd.h>
#endif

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

static KuString ku_string_static(const uint8_t *bytes, size_t n) {
    return (KuString){(uint8_t *)bytes, n, 0, KU_STRING_STATIC};
}

static KuError ku_error_make(KuString domain, KuString code, KuString message) {
    return (KuError){domain, code, message};
}

#include "c_fs_common.c"
#include "c_fs_cwd.c"

KuBootstrapResult_KuProjectionString KuBootstrapFsCwd(void) {
    /* Other functions in the shared filesystem header are only needed by I/O. */
    (void)ku_fs_allocate;
    (void)ku_fs_release;
    (void)ku_fs_path_valid;
    return ku_fs_cwd();
}
