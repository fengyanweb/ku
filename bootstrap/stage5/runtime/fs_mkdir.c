#include "fs_mutation.h"
#include "c_fs_mkdir.c"

KuBootstrapResultNull KuBootstrapFsMkdir(const KuProjectionString *path) {
    return ku_fs_mkdir(*path);
}
