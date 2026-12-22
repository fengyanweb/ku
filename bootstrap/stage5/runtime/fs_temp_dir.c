#include "fs_temp.h"

KuBootstrapResult_KuProjectionString KuBootstrapFsTempDir(const KuProjectionString *parent) {
    return ku_fs_temp(*parent, true);
}
