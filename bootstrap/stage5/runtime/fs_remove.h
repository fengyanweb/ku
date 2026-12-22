#ifndef KU_BOOTSTRAP_FS_REMOVE_H
#define KU_BOOTSTRAP_FS_REMOVE_H

/* emit-c retains working-directory lookup. The driver may instead bind
 * the executable-relative locator before compiling this provider. */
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
#include "c_fs_kind.c"
#include "c_fs_remove.c"

#endif
