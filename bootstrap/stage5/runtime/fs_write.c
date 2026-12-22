#include "fs_mutation.h"
#include "c_fs_write.c"

KuBootstrapResultNull KuBootstrapFsWrite(const KuProjectionString *path,
                                        const KuProjectionString *text) {
    return ku_fs_write(*path, *text);
}
