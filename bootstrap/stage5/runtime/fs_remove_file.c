#include "fs_remove.h"

KuBootstrapResultNull KuBootstrapFsRemoveFile(const KuProjectionString *path) {
    (void)ku_fs_is_dir; /* The shared implementation calls ku_fs_kind directly. */
    return ku_fs_remove(*path, false);
}
