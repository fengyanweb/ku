#include "fs_mutation.h"
#ifndef _WIN32
#include <dirent.h>
#endif

/* The checked [str] ABI is shared with cli.args. Keep this provider in
 * its own translation unit, without linking CLI startup or argument state. */
typedef struct { size_t len; KuProjectionString *data; size_t capacity; } KuGuardStringArray;
typedef struct {
    bool ok;
    KuGuardStringArray value;
    KuBootstrapError error;
} KuBootstrapResultStringArray;
typedef KuGuardStringArray KuArray_str;
typedef KuBootstrapResultStringArray KuResult_array_str;

#include "c_fs_read_dir.c"

KuBootstrapResultStringArray KuBootstrapFsReadDir(const KuProjectionString *path) {
    /* On success the caller owns the array and all its entries. */
    return ku_fs_read_dir(*path);
}
