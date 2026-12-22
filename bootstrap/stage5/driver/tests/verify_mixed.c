/* C11. Include the installed runtime directory for checked_int.h.
 * Success prints exactly -9223372036854775808|ok followed by a newline. */
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static size_t calls, fail_at, live;

static void arm(size_t n) {
    calls = 0;
    fail_at = n;
}
static void *allocate(size_t count, size_t size, int clear) {
    if (++calls == fail_at) return NULL;
    void *ptr = clear ? calloc(count, size) : malloc(size);
    assert(ptr);
    ++live;
    return ptr;
}
static void release(void *ptr) {
    if (ptr) { assert(live > 0); --live; }
    free(ptr);
}
#define KU_OB_MIXED 1
#define malloc(size) allocate(1, (size), 0)
#define calloc(n, size) allocate((n), (size), 1)
#define free(ptr) release((ptr))
#include "objects.h"
#undef malloc
#undef calloc
#undef free

/* Backing bytes are borrowed test inputs that force the owned-copy path.
 * Never transfer or drop them. Use ku_ob_copy to form an actual owner. */
static KuProjectionString input(uint8_t *ptr, size_t len) {
    return (KuProjectionString){ptr, len, len, KU_PROJECTION_STRING_OWNED};
}
static KuObPayload lookup(const KuObMap *map, KuProjectionString key) {
    KuObPayload view = {0};
    assert(ku_ob_get(map, key, &view));
    assert(view.borrowed == view.is_text);
    return view;
}

static void transfers(void) {
    uint8_t bytes[] = {'a', 0, 'b'};
    KuProjectionString key = input(bytes, sizeof(bytes));
    KuObMap m = {0};
    for (size_t n = 1; n <= 3; ++n) {
        arm(n);
        assert(!ku_ob_put(&m, key, ku_ob_string(key)));
        assert(calls == n && !live && !m.length && !m.capacity && !m.entries);
    }

    arm(0);
    KuProjectionString text = {0};
    assert(ku_ob_copy(key, &text));
    uint8_t *owner = text.ptr;
    for (size_t n = 1; n <= 2; ++n) {
        arm(n);
        assert(!ku_ob_take_text(&m, key, &text));
        assert(text.ptr == owner && live == 1 && !m.entries);
    }
    arm(0);
    assert(ku_ob_take_text(&m, key, &text));
    assert(!text.ptr && !text.len && !text.storage && m.length == 1 && live == 3);
    KuObPayload view = lookup(&m, key);
    assert(view.text.ptr == owner && ku_ob_same(view.text, key));
    assert(!ku_ob_take(&m, key, &view));
    assert(view.text.ptr == owner && lookup(&m, key).text.ptr == owner);

    KuObPayload saved = {0};
    arm(1);
    assert(!ku_ob_clone_payload(view, &saved));
    assert(!saved.is_text && !saved.number && live == 3);
    arm(1);
    assert(!ku_ob_put(&m, view.text, view));
    assert(live == 3 && lookup(&m, key).text.ptr == owner);
    arm(0);
    assert(ku_ob_clone_payload(view, &saved));
    assert(!saved.borrowed && saved.text.ptr != owner && ku_ob_equal(saved, view));
    /* Both key and value alias the entry that is about to be replaced. */
    assert(ku_ob_put(&m, view.text, view));
    ku_ob_drop_payload(&view);
    assert(!view.is_text && live == 4 && ku_ob_equal(saved, lookup(&m, key)));

    arm(1);
    assert(ku_ob_put(&m, key, ku_ob_int(INT64_MIN)));
    assert(!calls && live == 3);
    assert(ku_ob_equal(lookup(&m, key), ku_ob_int(INT64_MIN)));
    assert(!ku_ob_equal(saved, lookup(&m, key)));
    assert(ku_ob_take(&m, key, &saved));
    assert(!saved.is_text && !saved.number && !calls);
    assert(ku_ob_same(lookup(&m, key).text, key));
    KuObPayload fallback = ku_ob_int(77);
    assert(!ku_ob_get(&m, ku_ob_static("missing"), &fallback));
    assert(ku_ob_equal(fallback, ku_ob_int(77)));
    ku_ob_drop(&m);
    assert(!live);
}

static void growth(void) {
    arm(0);
    KuObMap m = {0}, dest = {0};
    uint8_t bytes[] = {1, 0, 'a'};
    KuProjectionString key = input(bytes, sizeof(bytes));
    for (int i = 0; i < 5; ++i) {
        bytes[0] = (uint8_t)(1 + i * 8);
        assert(ku_ob_put(&m, key, i % 2 ? ku_ob_string(key) : ku_ob_int(i)));
    }
    assert(m.capacity == 8 && m.length == 5);
    KuObPayload pending = {0};
    assert(ku_ob_clone_payload(ku_ob_string(key), &pending));
    uint8_t *ptr = pending.text.ptr;
    size_t baseline = live;
    bytes[0] = 41;
    for (size_t n = 1; n <= 2; ++n) {
        arm(n);
        assert(!ku_ob_take(&m, key, &pending));
        assert(m.length == 5 && m.capacity == 8 && live == baseline);
        assert(pending.is_text && pending.text.ptr == ptr);
    }
    for (size_t n = 1; n <= 3; ++n) {
        arm(n);
        assert(!ku_ob_put(&m, key, pending));
        assert(m.length == 5 && m.capacity == 8 && live == baseline);
    }
    arm(0);
    assert(ku_ob_take(&m, key, &pending));
    assert(!pending.is_text && !pending.number && lookup(&m, key).text.ptr == ptr);
    assert(m.length == 6 && m.capacity == 16);
    for (int i = 0; i < 5; ++i) {
        bytes[0] = (uint8_t)(1 + i * 8);
        assert(ku_ob_equal(lookup(&m, key), i % 2 ? ku_ob_string(key) : ku_ob_int(i)));
    }
    /* Insert using a borrowed key and value across a second growth. */
    for (int i = 0; i < 5; ++i) {
        bytes[0] = (uint8_t)(49 + i * 8);
        assert(ku_ob_put(&m, key, ku_ob_int(i)));
    }
    uint8_t unique[] = {0x7f, 0, 'b'};
    assert(ku_ob_put(&m, key, ku_ob_string(input(unique, sizeof(unique)))));
    KuObPayload view = lookup(&m, key);
    assert(ku_ob_put(&m, view.text, view));
    assert(m.capacity == 32 && m.length == 12);
    KuProjectionString extra = input(unique, sizeof(unique));
    view = lookup(&m, key);
    assert(lookup(&m, extra).text.ptr != view.text.ptr);
    assert(ku_ob_equal(lookup(&m, extra), view));

    KuProjectionString empty = ku_ob_static("");
    KuObPayload zero = ku_ob_int(0);
    assert(ku_ob_take(&m, empty, &zero));
    assert(!ku_ob_equal(lookup(&m, empty), ku_ob_string(empty)));
    assert(ku_ob_put(&m, empty, ku_ob_string(input(bytes, 0))));
    assert(ku_ob_equal(lookup(&m, empty), ku_ob_string(empty)));
    arm(0);
    assert(ku_ob_clone(&m, &dest));
    const size_t points = calls;
    assert(points > m.length);
    ku_ob_drop(&dest);
    assert(ku_ob_put(&dest, key, ku_ob_int(97)));
    baseline = live;
    for (size_t n = 1; n <= points; ++n) {
        arm(n);
        assert(!ku_ob_clone(&m, &dest));
        assert(calls == n && baseline == live && dest.length == 1 && m.length == 13);
        assert(ku_ob_equal(lookup(&dest, key), ku_ob_int(97)));
        assert(ku_ob_equal(lookup(&m, extra), ku_ob_string(extra)));
    }
    arm(0);
    assert(ku_ob_clone(&m, &dest));
    assert(lookup(&m, extra).text.ptr != lookup(&dest, extra).text.ptr);
    assert(ku_ob_clone(&dest, &dest));
    ku_ob_drop(&m);
    assert(ku_ob_equal(lookup(&dest, extra), ku_ob_string(extra)));
    ku_ob_drop(&dest);
    assert(!live);
}

int main(void) {
    transfers();
    growth();
    ku_ob_print(ku_ob_int(INT64_MIN));
    ku_ob_print(ku_ob_string(ku_ob_static("|ok\n")));
    return 0;
}
