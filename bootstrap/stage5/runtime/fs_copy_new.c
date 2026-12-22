/* emit-c does not inject the feature macros used by installed builds. */
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include "fs_mutation.h"
#if !defined(_WIN32)
#include <unistd.h>
#endif
#include "c_fs_publish.c"
#include "c_fs_kind.c"
#include "c_fs_copy.c"

KuBootstrapResultNull KuBootstrapFsCopyNew(const KuProjectionString *source,
                                          const KuProjectionString *target) {
    /* copy_new uses the binary publication primitives, not the UTF-8 writer. */
    (void)ku_fs_publish;
    (void)ku_fs_is_dir;
    return ku_fs_copy_new(*source, *target);
}
