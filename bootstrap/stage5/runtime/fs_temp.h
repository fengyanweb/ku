#ifndef KU_BOOTSTRAP_FS_TEMP_H
#define KU_BOOTSTRAP_FS_TEMP_H

/* emit-c units must select the same filesystem interfaces before any
 * system header, even when the launcher did not inject a locator. */
#if defined(_WIN32) && !defined(_CRT_RAND_S)
#define _CRT_RAND_S
#endif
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

typedef struct {
    bool ok;
    KuProjectionString value;
    KuBootstrapError error;
} KuBootstrapResult_KuProjectionString;
typedef KuBootstrapResult_KuProjectionString KuResult_str;

#include "c_fs_kind.c"
#include "c_fs_temp.c"

#endif
