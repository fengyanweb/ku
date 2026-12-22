/* emit-c has no driver-injected feature macros or executable-relative locator. */
#if defined(__linux__) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include "fs_mutation.h"
#if !defined(_WIN32)
#include <unistd.h>
#endif
#include "c_fs_publish.c"

KuBootstrapResultNull KuBootstrapFsWritePair(const KuProjectionString *left,
                                            const KuProjectionString *left_text,
                                            const KuProjectionString *right,
                                            const KuProjectionString *right_text) {
    return ku_fs_publish(*left, *left_text, *right, *right_text, 2);
}
