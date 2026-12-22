/* This provider borrows the entire view until ku_sj_encode returns. Its
 * result owns the output bytes, or carries the encoder's original error. */
#include "strings_json.h"

typedef struct {
    bool ok;
    KuProjectionString value;
    KuBootstrapError error;
} KuBootstrapResult_KuProjectionString;

KuBootstrapResult_KuProjectionString KuBootstrapJsonEncode(const KuGuardStringArray *items) {
    KuBootstrapResult_KuProjectionString result = {0};
    /* Match the linked [str] view validator, including legacy capacity 0. */
    if (!items || (items->capacity && items->len > items->capacity)
            || items->capacity > SIZE_MAX / sizeof(KuProjectionString)
            || items->len > SIZE_MAX / sizeof(KuProjectionString)
            || (!items->data && (items->len || items->capacity))) {
        result.error = ku_sj_error("json", "stringify_error", "invalid string layout").error;
        return result;
    }
    KuBootstrapResultNull status = ku_sj_encode(items->data, items->len, true, &result.value);
    result.ok = status.ok;
    if (!status.ok) result.error = status.error;
    return result;
}
