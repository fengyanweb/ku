#include "input_bridge.h"

KuBootstrapResult_KuProjectionString KuBootstrapInputLine(void) {
    return read_line(NULL, 0);
}
