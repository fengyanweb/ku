#ifndef KU_BOOTSTRAP_OBJECTS_H
#define KU_BOOTSTRAP_OBJECTS_H

/* Specialized payloads. Match the ordinary object
 * ABI's byte hashing, 3/4 growth threshold and borrowed-key insertion rule.
 * No callback, heap root, or global initialization is required. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#if defined(KU_OB_LINKED) && (defined(KU_OB_ARGS) || defined(KU_OB_TEXT) || defined(KU_OB_MIXED))
#error "linked dictionary slots use integer storage"
#endif

#ifndef KU_OB_LINKED
#include "checked_int.h"

enum { KU_PROJECTION_STRING_OWNED = 1 };
typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct { bool ok; uint8_t value; KuBootstrapError error; } KuBootstrapResultNull;

static inline KuProjectionString ku_ob_static(const char *s) {
    return (KuProjectionString){(uint8_t *)s, strlen(s), 0, 0};
}

static inline KuBootstrapResultNull ku_ob_error(const char *message) {
    KuBootstrapResultNull result = {0};
    result.error.message = ku_ob_static(message);
    return result;
}

#endif /* KU_OB_LINKED: reuse the linked projection string ABI */

static inline void ku_ob_drop_text(KuProjectionString *s) {
    if (s->storage == KU_PROJECTION_STRING_OWNED) free(s->ptr);
    *s = (KuProjectionString){0};
}

static inline bool ku_ob_copy(KuProjectionString src, KuProjectionString *out) {
#ifdef KU_OB_LINKED
    /* A readonly view may outlive its backing owner inside a longer-lived map.
     * This tag belongs to the by-value descriptor only. Always snapshot key bytes. */
    src.storage = KU_PROJECTION_STRING_OWNED;
#endif
    if (src.storage == KU_PROJECTION_STRING_OWNED) {
        uint8_t *owned = malloc(src.len ? src.len : 1);
        if (!owned) return false;
        if (src.len) memcpy(owned, src.ptr, src.len);
        src.ptr = owned;
        src.capacity = src.len ? src.len : 1;
    }
    *out = src;
    return true;
}

static inline bool ku_ob_same(KuProjectionString x, KuProjectionString y) {
    return x.len == y.len && (x.len == 0 || memcmp(x.ptr, y.ptr, x.len) == 0);
}

#ifndef KU_OB_LINKED
static inline KuBootstrapResultNull ku_ob_missing(KuProjectionString key) {
    static const char prefix[] = "missing object key: ";
    if (key.len > SIZE_MAX - (sizeof(prefix) - 1)) return ku_ob_error("out of memory");
    size_t len = sizeof(prefix) - 1 + key.len;
    uint8_t *data = malloc(len);
    if (!data) return ku_ob_error("out of memory");
    memcpy(data, prefix, sizeof(prefix) - 1);
    if (key.len) memcpy(data + sizeof(prefix) - 1, key.ptr, key.len);
    KuBootstrapResultNull error = {0};
    error.error.message = (KuProjectionString){data, len, len, KU_PROJECTION_STRING_OWNED};
    error.error.domain = ku_ob_static("object");
    error.error.code = ku_ob_static("missing_key");
    return error;
}

#endif

#ifdef KU_OB_ARGS
static inline KuBootstrapResultNull ku_ob_bounds(int64_t i, size_t n) {
    char tmp[160];
    int len = snprintf(tmp, sizeof(tmp),
        "array/index_out_of_bounds: index %lld out of bounds for length %zu", (long long)i, n);
    if (len < 0 || (size_t)len >= sizeof(tmp)) return ku_ob_error("array index out of bounds");
    KuBootstrapResultNull error = {0};
    KuProjectionString message = {(uint8_t *)tmp, (size_t)len, sizeof(tmp), KU_PROJECTION_STRING_OWNED};
    if (!ku_ob_copy(message, &error.error.message)) return ku_ob_error("out of memory");
    return error;
}

/* Same ABI as the ordinary cli_args provider. In particular argv on Windows
 * owns its UTF-8 strings. Only the provider is allowed to read process argv. */
typedef struct { size_t len; KuProjectionString *data; size_t capacity; } KuGuardStringArray;
typedef struct {
    bool ok;
    KuGuardStringArray value;
    KuBootstrapError error;
} KuBootstrapResultStringArray;
extern KuBootstrapResultStringArray KuBootstrapCliArgs(void);
static inline void ku_ob_drop_args(KuGuardStringArray *args) {
    for (size_t i = 0; i < args->len; ++i) ku_ob_drop_text(args->data + i);
    free(args->data);
    *args = (KuGuardStringArray){0};
}
#endif

#if defined(KU_OB_TEXT) && defined(KU_OB_MIXED)
#error "KU_OB_TEXT and KU_OB_MIXED are mutually exclusive"
#elif defined(KU_OB_MIXED)
typedef struct {
    bool is_text;
    bool borrowed;
    union {
        int64_t number;
        KuProjectionString text;
    };
} KuObPayload;

static inline KuObPayload ku_ob_int(int64_t n) {
    return (KuObPayload){.number = n};
}

/* Wrap the original representation without copying its bytes. An owned
 * string passed as a temporary argument to put/equal/print stays owned by
 * its caller. Use take_text to move an independent live owner into a map. */
static inline KuObPayload ku_ob_string(KuProjectionString s) {
    return (KuObPayload){.is_text = true, .text = s};
}

static inline bool ku_ob_equal(KuObPayload a, KuObPayload b) {
    if (a.is_text != b.is_text) return false;
    return a.is_text ? ku_ob_same(a.text, b.text) : a.number == b.number;
}

static inline void ku_ob_print(KuObPayload value) {
    if (!value.is_text) printf("%lld", (long long)value.number);
    else if (value.text.len) fwrite(value.text.ptr, 1, value.text.len, stdout);
}

/* out is a distinct, empty slot. Never publish an alias on copy failure. */
static inline bool ku_ob_clone_payload(KuObPayload src, KuObPayload *out) {
    if (src.is_text) {
        KuProjectionString tmp = {0};
        if (!ku_ob_copy(src.text, &tmp)) return false;
        *out = ku_ob_string(tmp);
    } else {
        *out = ku_ob_int(src.number);
    }
    return true;
}

static inline void ku_ob_drop_payload(KuObPayload *value) {
    if (value->is_text && !value->borrowed) ku_ob_drop_text(&value->text);
    *value = (KuObPayload){0};
}
#elif defined(KU_OB_TEXT)
typedef KuProjectionString KuObPayload;
#else
typedef int64_t KuObPayload;
#endif

typedef struct {
    KuProjectionString key;
    KuObPayload value;
    bool used;
} KuObEntry;
typedef struct {
    KuObEntry *entries;
    size_t length;
    size_t capacity;
} KuObMap;

static inline void ku_ob_drop(KuObMap *map) {
    for (size_t i = 0; i < map->capacity; ++i) {
        if (map->entries[i].used) {
            ku_ob_drop_text(&map->entries[i].key);
#ifdef KU_OB_TEXT
            ku_ob_drop_text(&map->entries[i].value);
#elif defined(KU_OB_MIXED)
            ku_ob_drop_payload(&map->entries[i].value);
#endif
        }
    }
    free(map->entries);
    *map = (KuObMap){0};
}

static inline KuObEntry *ku_ob_slot(const KuObMap *map, KuProjectionString key) {
    if (!map->capacity) return NULL;
    uint64_t hash = UINT64_C(1469598103934665603);
    for (size_t i = 0; i < key.len; ++i) {
        hash ^= key.ptr[i];
        hash *= UINT64_C(1099511628211);
    }
    size_t mask = map->capacity - 1;
    size_t pos = (size_t)hash & mask;
    for (size_t i = 0; i < map->capacity; ++i) {
        KuObEntry *e = map->entries + pos;
        if (!e->used || ku_ob_same(e->key, key)) return e;
        pos = (pos + 1) & mask;
    }
    return NULL;
}

static inline bool ku_ob_grow(KuObMap *map) {
    if (map->capacity > SIZE_MAX / 2 / sizeof(KuObEntry)) return false;
    size_t cap = map->capacity ? map->capacity * 2 : 8;
    KuObMap next = {calloc(cap, sizeof(KuObEntry)), map->length, cap};
    if (!next.entries) return false;
    for (size_t i = 0; i < map->capacity; ++i) {
        if (!map->entries[i].used) continue;
        KuObEntry *slot = ku_ob_slot(&next, map->entries[i].key);
        if (!slot || slot->used) {
            /* The old table still owns all keys until the swap. */
            free(next.entries);
            return false;
        }
        *slot = map->entries[i];
    }
    free(map->entries);
    *map = next;
    return true;
}

/* Commit ownership only after all fallible work has succeeded. */
static inline bool ku_ob_insert(KuObMap *map, KuProjectionString key, KuObPayload value) {
    KuObEntry *slot = ku_ob_slot(map, key);
    if (slot && slot->used) {
#ifdef KU_OB_TEXT
        ku_ob_drop_text(&slot->value);
#elif defined(KU_OB_MIXED)
        ku_ob_drop_payload(&slot->value);
#endif
        slot->value = value;
        return true;
    }
    KuProjectionString saved = {0};
    if (!ku_ob_copy(key, &saved)) return false;
    if (map->length + 1 >= map->capacity - map->capacity / 4) {
        if (!ku_ob_grow(map)) {
            ku_ob_drop_text(&saved);
            return false;
        }
        slot = ku_ob_slot(map, key);
    }
    if (!slot || slot->used) {
        ku_ob_drop_text(&saved);
        return false;
    }
    *slot = (KuObEntry){saved, value, true};
    ++map->length;
    return true;
}

#if defined(KU_OB_TEXT) || defined(KU_OB_MIXED)
/* value must be a separate writable owner, never a slot in map. */
static inline bool ku_ob_take(KuObMap *map, KuProjectionString key, KuObPayload *value) {
#ifdef KU_OB_MIXED
    if (value->borrowed) return false;
#endif
    if (!ku_ob_insert(map, key, *value)) return false;
    *value = (KuObPayload){0};
    return true;
}
#endif

#ifdef KU_OB_MIXED
/* Only a separate string owner may be moved here, never a lookup's text. */
static inline bool ku_ob_take_text(KuObMap *map, KuProjectionString key, KuProjectionString *value) {
    if (!ku_ob_insert(map, key, ku_ob_string(*value))) return false;
    *value = (KuProjectionString){0};
    return true;
}
#endif

static inline bool ku_ob_put(KuObMap *map, KuProjectionString key, KuObPayload value) {
#ifdef KU_OB_TEXT
    KuProjectionString saved = {0};
    if (!ku_ob_copy(value, &saved)) return false;
    if (!ku_ob_insert(map, key, saved)) {
        ku_ob_drop_text(&saved);
        return false;
    }
    return true;
#elif defined(KU_OB_MIXED)
    /* Snapshot before replacing: key or value can be borrowed from map,
     * even from the slot being replaced. */
    KuObPayload saved = {0};
    if (!ku_ob_clone_payload(value, &saved)) return false;
    if (!ku_ob_insert(map, key, saved)) {
        ku_ob_drop_payload(&saved);
        return false;
    }
    return true;
#else
    return ku_ob_insert(map, key, value);
#endif
}

static inline bool ku_ob_clone(const KuObMap *src, KuObMap *out) {
    KuObMap tmp = {0};
    for (size_t i = 0; i < src->capacity; ++i) {
        const KuObEntry *e = src->entries + i;
        if (e->used && !ku_ob_put(&tmp, e->key, e->value)) {
            ku_ob_drop(&tmp);
            return false;
        }
    }
    ku_ob_drop(out);
    *out = tmp;
    return true;
}

/* Borrow until the next mutation. On a miss preserve the caller's fallback.
 * Clone before retaining a lookup across a write or beyond map's lifetime. */
static inline bool ku_ob_get(const KuObMap *map, KuProjectionString key, KuObPayload *out) {
    const KuObEntry *e = ku_ob_slot(map, key);
    if (!e || !e->used) return false;
    *out = e->value;
#ifdef KU_OB_MIXED
    out->borrowed = out->is_text;
#endif
    return true;
}

#ifndef KU_OB_LINKED
/* Keep the arithmetic failure path local to the entry, so that owned
 * strings, arguments and tables are released even on overflow. */
static inline const char *ku_ob_math(char op, int64_t lhs, int64_t rhs, int64_t *out) {
    uint32_t rc;
    switch (op) {
        case '+': rc = ku_int_add(lhs, rhs, out); break;
        case '-': rc = ku_int_sub(lhs, rhs, out); break;
        case '*': rc = ku_int_mul(lhs, rhs, out); break;
        case '/': rc = ku_int_div(lhs, rhs, out); break;
        case '%': rc = ku_int_rem(lhs, rhs, out); break;
        case '~': rc = ku_int_neg(lhs, out); break;
        default: return "invalid integer operation";
    }
    if (rc == KU_INT_OK) return NULL;
    return rc == KU_INT_DIV_ZERO ? "division by zero" : "integer overflow";
}
#endif

#endif
