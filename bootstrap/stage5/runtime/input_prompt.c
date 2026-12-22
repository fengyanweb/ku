#include "input_bridge.h"

KuBootstrapResult_KuProjectionString KuBootstrapInputPrompt(const KuProjectionString *prompt) {
    return read_line((const char *)prompt->ptr, prompt->len);
}
