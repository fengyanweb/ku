/* Borrow the source through the same checked encoder as provider 18.
 * The output string or error belongs to the result carrier. */
#include "strings_json.h"

typedef struct {
    bool ok;
    KuProjectionString value;
    KuBootstrapError error;
} KuBootstrapResult_KuProjectionString;

KuBootstrapResult_KuProjectionString KuBootstrapJsonEncodeStr(const KuProjectionString *item) {
    KuBootstrapResult_KuProjectionString result = {0};
    if (!item || (item->capacity && item->len > item->capacity)
            || (!item->ptr && (item->len || item->capacity))) {
        result.error = ku_sj_error("json", "stringify_error", "invalid string layout").error;
        return result;
    }
    KuBootstrapResultNull status = ku_sj_encode(item, 1, false, &result.value);
    result.ok = status.ok;
    if (!status.ok) result.error = status.error;
    return result;
}
