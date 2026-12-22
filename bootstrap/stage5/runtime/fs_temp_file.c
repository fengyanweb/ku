#include "fs_temp.h"

KuBootstrapResult_KuProjectionString KuBootstrapFsTempFile(const KuProjectionString *parent) {
    return ku_fs_temp(*parent, false);
}
