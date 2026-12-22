/* Exercise the installed header in isolation. Test-only failpoints track all
 * allocations in the reader, including unwind of a partially cloned subtree. */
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
static void check_oom(KuBootstrapError *error) {
    error_is(error, "object", "out_of_memory", "object allocation failed");
}
static void bounds(KuLJValue parent, int64_t index, const char *message) {
    size_t before = live;
    KuLJResult_int bad = ku_lj_project_index_int(parent, index);
    assert(!bad.ok);
    error_is(&bad.error, "array", "index_out_of_bounds", message);
    assert(live == before);
    attempts = 0;
    deny_at = 1;
    KuLJResult_str denied = ku_lj_project_index_str(parent, index);
    deny_at = 0;
    assert(!denied.ok && attempts == 1);
    check_oom(&denied.error);
    assert(live == before);
}
static void clone_failures(KuLJValue owner) {
    size_t before = live;
    attempts = 0;
    KuLJResult_kuvalue copy = ku_lj_value_index_result(owner, 2);
    size_t total = attempts;
    assert(copy.ok && copy.value.tag == KU_LJ_ARRAY && total > 3);
    ku_lj_value_drop(&copy.value);
    assert(live == before);
    for (size_t n = 1; n <= total; n++) {
        attempts = 0;
        deny_at = n;
        KuLJResult_kuvalue denied = ku_lj_value_index_result(owner, 2);
        deny_at = 0;
        assert(!denied.ok && denied.value.tag == KU_LJ_NULL && attempts >= n);
        check_oom(&denied.error);
        assert(live == before);
        KuLJResult_kuvalue retry = ku_lj_value_index_result(owner, 2);
        assert(retry.ok && retry.value.tag == KU_LJ_ARRAY);
        ku_lj_value_drop(&retry.value);
        assert(live == before);
    }
    printf("nested clone failpoints: %zu\n", total);
}
int main(void) {
    KuLJResult_kuvalue document = ku_lj_json_parse(literal(
        "[17,\"a\\u0000b\",[\"child\",{\"n\":42,\"more\":[\"leaf\"]}],null,[]]"));
    assert(document.ok);
    KuLJValue owner = document.value;
    size_t before = live;
    assert(before > 0);
    attempts = 0;
    KuLJResult_int n = ku_lj_project_index_int(owner, 0);
    assert(n.ok && n.value == 17 && attempts == 0);
    KuLJResult_str wrong = ku_lj_project_index_str(owner, 0);
    assert(!wrong.ok);
    error_is(&wrong.error, "value", "type_mismatch", "expected str value");
    KuLJResult_int rejected = ku_lj_project_index_int(owner, 2);
    assert(!rejected.ok);
    error_is(&rejected.error, "value", "type_mismatch", "expected int value");
    KuLJResult_kuvalue nil = ku_lj_value_index_result(owner, 3);
    assert(nil.ok && nil.value.tag == KU_LJ_NULL);
    rejected = ku_lj_project_index_int(nil.value, 0);
    assert(!rejected.ok);
    error_is(&rejected.error, "array", "not_an_array", "expected array value");
    ku_lj_value_drop(&nil.value);
    KuLJResult_kuvalue empty = ku_lj_value_index_result(owner, 4);
    assert(empty.ok && empty.value.tag == KU_LJ_ARRAY);
    bounds(empty.value, 0, "array index out of bounds: 0");
    ku_lj_value_drop(&empty.value);
    bounds(owner, 5, "array index out of bounds: 5");
    bounds(owner, -1, "array index out of bounds: -1");
    bounds(owner, INT64_MIN, "array index out of bounds: -9223372036854775808");
    bounds(owner, INT64_MAX, "array index out of bounds: 9223372036854775807");
    assert(live == before);
    attempts = 0;
    deny_at = 1;
    KuLJResult_str denied = ku_lj_project_index_str(owner, 1);
    deny_at = 0;
    assert(!denied.ok && attempts == 1);
    check_oom(&denied.error);
    assert(live == before);
    clone_failures(owner);
    KuLJResult_str text = ku_lj_project_index_str(owner, 1);
    KuLJResult_kuvalue part = ku_lj_value_index_result(owner, 2);
    assert(text.ok && part.ok);
    ku_lj_value_drop(&owner);
    assert(text.value.len == 3 && !memcmp(text.value.ptr, "a\0b", 3));
    ku_lj_string_drop(&text.value);
    KuLJResult_kuvalue object = ku_lj_value_index_result(part.value, 1);
    assert(object.ok);
    ku_lj_value_drop(&part.value);
    n = ku_lj_project_int(object.value, literal("n"));
    assert(n.ok && n.value == 42);
    rejected = ku_lj_project_index_int(object.value, 0);
    assert(!rejected.ok);
    error_is(&rejected.error, "array", "not_an_array", "expected array value");
    ku_lj_value_drop(&object.value);
    assert(live == 0);
    puts("checked indexing, parent and child lifetimes, bounds, type errors and cleanup");
    return 0;
}
