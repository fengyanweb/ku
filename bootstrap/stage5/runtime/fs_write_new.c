/* emit-c has no driver-injected feature macros or executable-relative locator. */
#if defined(__linux__) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include "fs_mutation.h"
#if !defined(_WIN32)
#include <unistd.h>
#endif
#include "c_fs_publish.c"

KuBootstrapResultNull KuBootstrapFsWriteNew(const KuProjectionString *path,
                                           const KuProjectionString *text) {
    return ku_fs_publish(*path, *text, (KuString){0}, (KuString){0}, 1);
}
