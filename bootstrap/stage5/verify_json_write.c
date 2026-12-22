/* Standalone, no compiler or runtime dependencies beyond the installed header.
 * The test counts its own reader and writer allocations, including failed
 * calls and the unwind after allocating sort scratch for over eight keys. */
#include <float.h>
#include <assert.h>
#include <errno.h>
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef NDEBUG
#error This verifier requires assertions
#endif

typedef struct { uint8_t *ptr; size_t len, capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
enum { KU_PROJECTION_STRING_STATIC = 0, KU_PROJECTION_STRING_OWNED = 1 };
static size_t attempts, deny_at, live;

static void *test_malloc(size_t n) {
    if (++attempts == deny_at) return NULL;
    void *p = malloc(n);
    if (p) ++live;
    return p;
}
static void *test_calloc(size_t n, size_t len) {
    if (++attempts == deny_at) return NULL;
    void *p = calloc(n, len);
    if (p) ++live;
    return p;
}
static void *test_realloc(void *ptr, size_t n) {
    assert(n > 0);
    if (++attempts == deny_at) return NULL;
    bool fresh = ptr == NULL;
    void *p = realloc(ptr, n);
    if (p && fresh) ++live;
    return p;
}
static void test_free(void *p) {
    if (!p) return;
    assert(live > 0);
    --live;
    free(p);
}
#define malloc(n) test_malloc(n)
#define calloc(n,len) test_calloc((n),(len))
#define realloc(ptr,n) test_realloc((ptr),(n))
#define free(ptr) test_free(ptr)
#include "linked_json.h"
#ifdef KU_LINKED_JSON_WRITE_H
#error A reader-only provider must not enable the writer
#endif
#define KU_LJ_WRITE 1
#include "linked_json.h"
#include "linked_json.h"
#undef malloc
#undef calloc
#undef realloc
#undef free

static KuProjectionString literal(const char *text) {
    return ku_lj_string_static((const uint8_t *)text, strlen(text));
}
static void error_is(KuBootstrapError *error, const char *domain,
                     const char *code, const char *message) {
    assert(ku_lj_string_equal(error->domain, literal(domain)));
    assert(ku_lj_string_equal(error->code, literal(code)));
    assert(ku_lj_string_equal(error->message, literal(message)));
    ku_lj_error_drop(error);
}

static void encoded_is(const KuLJValue *owner, const char *expected) {
    size_t baseline = live;
    KuLJResult_str out = ku_lj_json_encode(owner);
    assert(out.ok && out.value.storage == KU_PROJECTION_STRING_OWNED);
    assert(ku_lj_string_equal(out.value, literal(expected)));
    ku_lj_string_drop(&out.value);
    assert(live == baseline);
}

static void rejected(const KuLJValue *owner, const char *code, const char *message) {
    size_t baseline = live;
    KuLJResult_str out = ku_lj_json_encode(owner);
    assert(!out.ok && !out.value.ptr && !out.value.len);
    error_is(&out.error, "json", code, message);
    assert(live == baseline);
}

static void check_documents(void) {
    KuLJResult_kuvalue small = ku_lj_json_parse(literal(
        "{\"x\":true,\"a\\u0000\":3,\"a\":1,\"a\":2,"
        "\"data\":[-9223372036854775808,9223372036854775807,-0.0,1.0,1.25,"
        "1e20,false,null,[],{},\"\\b\\n\\t\\r\\\"\\\\\\ud83d\\udc4b\"]}"));
    assert(small.ok);
    encoded_is(&small.value,
        "{\"a\":2,\"a\\u0000\":3,\"data\":[-9223372036854775808,"
        "9223372036854775807,-0,1,1.25,100000000000000000000.0,"
        "false,null,[],{},\"\\u0008\\n\\t\\r\\\"\\\\\xf0\x9f\x91\x8b\"],\"x\":true}");
    KuLJResult_int key = ku_lj_project_int(small.value, literal("a"));
    assert(key.ok && key.value == 2);
    ku_lj_value_drop(&small.value);
    assert(live == 0);

    const char *sorted =
        "{\"a\":1,\"b\":2,\"c\":3,\"d\":4,\"e\":5,\"f\":6,\"g\":7,\"h\":8,"
        "\"i\":[9,{\"message\":\"string long enough to grow the output\"}]}";
    KuLJResult_kuvalue document = ku_lj_json_parse(literal(
        "{\"i\":[9,{\"message\":\"string long enough to grow the output\"}],"
        "\"h\":8,\"b\":2,\"e\":5,\"c\":3,\"f\":6,\"d\":4,\"a\":1,\"g\":7}"));
    assert(document.ok);
    size_t baseline = live;
    attempts = 0;
    encoded_is(&document.value, sorted);
    size_t failures = attempts;
    assert(failures >= 3);
    for (size_t n = 1; n <= failures; ++n) {
        attempts = 0;
        deny_at = n;
        rejected(&document.value, "out_of_memory", "json allocation failed");
        deny_at = 0;
        assert(attempts == n && live == baseline);
        encoded_is(&document.value, sorted);
    }
    KuLJResult_str independent = ku_lj_json_encode(&document.value);
    assert(independent.ok);
    ku_lj_value_drop(&document.value);
    assert(ku_lj_string_equal(independent.value, literal(sorted)));
    ku_lj_string_drop(&independent.value);
    assert(live == 0);
    printf("output and sort allocation failpoints: %zu\n", failures);
}

static void check_numbers(void) {
    const double cases[] = { DBL_MIN, DBL_MAX, -0.125, 0.1, 0x1.0000000000001p0 };
    for (size_t i = 0; i < sizeof(cases)/sizeof(cases[0]); ++i) {
        const KuLJValue input = ku_lj_v_float(cases[i]);
        KuLJResult_str out = ku_lj_json_encode(&input);
        assert(out.ok);
        KuLJResult_kuvalue roundtrip = ku_lj_json_parse(out.value);
        ku_lj_string_drop(&out.value);
        assert(roundtrip.ok && roundtrip.value.tag == KU_LJ_FLOAT);
        assert(roundtrip.value.as.f == cases[i]);
        ku_lj_value_drop(&roundtrip.value);
        assert(live == 0);
    }
    const double invalid[] = { INFINITY, -INFINITY, NAN };
    for (size_t i = 0; i < sizeof(invalid)/sizeof(invalid[0]); ++i) {
        const KuLJValue input = ku_lj_v_float(invalid[i]);
        rejected(&input, "stringify_error", "json.stringify does not support non-finite float");
    }
}

static void check_boundaries(void) {
    const KuLJValue empty = ku_lj_v_null();
    encoded_is(&empty, "null");
    rejected(NULL, "stringify_error", "json.stringify does not support value");
    KuLJValue function = { .tag = KU_LJ_FUNCTION };
    rejected(&function, "stringify_error", "json.stringify does not support function");
    const KuLJValue invalid = ku_lj_v_str(literal("\xc0\x80"));
    rejected(&invalid, "stringify_error", "invalid utf-8 in json string");

    /* Borrow stack nodes here. They do not have heap ownership to drop. */
    KuLJValue children[KU_LJ_JSON_MAX_DEPTH + 2];
    KuLJValueArray rows[KU_LJ_JSON_MAX_DEPTH + 1];
    children[0] = empty;
    for (size_t i=0; i<=KU_LJ_JSON_MAX_DEPTH; ++i) {
        rows[i] = (KuLJValueArray){ 1, 1, &children[i] };
        children[i+1] = ku_lj_v_array(&rows[i]);
    }
    KuLJResult_str valid = ku_lj_json_encode(&children[KU_LJ_JSON_MAX_DEPTH]);
    assert(valid.ok && valid.value.len == 2 * KU_LJ_JSON_MAX_DEPTH + 4);
    ku_lj_string_drop(&valid.value);
    rejected(&children[KU_LJ_JSON_MAX_DEPTH+1], "stringify_error", "json value nesting is too deep");

    /* Six bytes for each escaped zero, two for quotes. Exercise the exact
     * limit plus one byte, without changing the verified runtime limits. */
    const size_t room = KU_LJ_JSON_MAX_OUTPUT_BYTES - 2;
    const size_t zeros = room / 6, tail = room % 6;
    uint8_t *bytes = calloc(zeros + tail + 1, 1);
    assert(bytes);
    memset(bytes + zeros, 'x', tail + 1);
    KuLJValue big = ku_lj_v_str(ku_lj_string_static(bytes, zeros + tail));
    valid = ku_lj_json_encode(&big);
    assert(valid.ok && valid.value.len == KU_LJ_JSON_MAX_OUTPUT_BYTES);
    ku_lj_string_drop(&valid.value);
    ++big.as.s.len;
    rejected(&big, "stringify_error", "json.stringify output is too large");
    free(bytes);
    assert(live == 0);
}

int main(void) {
    check_documents();
    check_numbers();
    check_boundaries();
    puts("checked ordering, escapes, numbers, borrowed owners, limits and unwind");
    return 0;
}
