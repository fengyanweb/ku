/* Standalone emit-c must enable the same exclusive rename APIs as build. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE
#endif
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#include "fs_mutation.h"
#if !defined(_WIN32)
#include <unistd.h>
#endif
#include "c_fs_kind.c"
#include "c_fs_move.c"

KuBootstrapResultNull KuBootstrapFsMoveNew(const KuProjectionString *source,
                                          const KuProjectionString *target) {
    (void)ku_fs_is_dir;
    return ku_fs_move_new(*source, *target);
}
