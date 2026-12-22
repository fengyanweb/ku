#ifndef KU_BOOTSTRAP_STRINGS_JSON_H
#define KU_BOOTSTRAP_STRINGS_JSON_H

/* Only linked for the [str] / str JSON lowering. Keep the projection and
 * CLI ABI checked by the ordinary link-plan wrapper. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "cli_utf8.h"

enum { KU_PROJECTION_STRING_OWNED = 1 };
typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { size_t len; KuProjectionString *data; size_t capacity; } KuGuardStringArray;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct { bool ok; uint8_t value; KuBootstrapError error; } KuBootstrapResultNull;
#ifdef KU_SJ_CLI
typedef struct { bool ok; KuGuardStringArray value; KuBootstrapError error; } KuBootstrapResultStringArray;
extern KuBootstrapResultStringArray KuBootstrapCliArgs(void);
#endif

/* src/backend/c.rs, KU_JSON_MAX_OUTPUT_BYTES. Count encoded bytes, including
 * punctuation and escape sequences, before allocating the output string. */
#define KU_SJ_MAX_OUTPUT ((size_t)1000000)

static inline KuProjectionString ku_sj_static(const char *s) {
    return (KuProjectionString){(uint8_t *)s, strlen(s), 0, 0};
}
static inline KuBootstrapResultNull ku_sj_error(const char *domain, const char *code, const char *message) {
    KuBootstrapResultNull r = {0};
    r.error = (KuBootstrapError){ku_sj_static(domain), ku_sj_static(code), ku_sj_static(message)};
    return r;
}
static inline KuBootstrapResultNull ku_sj_oom(void) {
    return ku_sj_error("json", "out_of_memory", "json allocation failed");
}
static inline void ku_sj_drop_str(KuProjectionString *s) {
    if (s->storage == KU_PROJECTION_STRING_OWNED) free(s->ptr);
    *s = (KuProjectionString){0};
}
static inline void ku_sj_drop_array(KuGuardStringArray *a) {
    for (size_t i = 0; i < a->len; ++i) ku_sj_drop_str(a->data + i);
    free(a->data);
    *a = (KuGuardStringArray){0};
}
static inline void ku_sj_take_str(KuProjectionString *dst, KuProjectionString *src) {
    if (dst == src) return;
    ku_sj_drop_str(dst);
    *dst = *src;
    *src = (KuProjectionString){0};
}
static inline void ku_sj_take_array(KuGuardStringArray *dst, KuGuardStringArray *src) {
    if (dst == src) return;
    ku_sj_drop_array(dst);
    *dst = *src;
    *src = (KuGuardStringArray){0};
}
static inline bool ku_sj_new_array(size_t n, KuGuardStringArray *empty) {
    if (!n) return true;
    if (n > SIZE_MAX / sizeof(KuProjectionString)) return false;
    KuProjectionString *data = calloc(n, sizeof(*data));
    if (!data) return false;
    *empty = (KuGuardStringArray){n, data, n};
    return true;
}
static inline bool ku_sj_clone_str(KuProjectionString s, KuProjectionString *empty) {
    if (s.storage == KU_PROJECTION_STRING_OWNED) {
        uint8_t *data = malloc(s.len ? s.len : 1);
        if (!data) return false;
        if (s.len) memcpy(data, s.ptr, s.len);
        s.ptr = data;
        s.capacity = s.len ? s.len : 1;
    }
    *empty = s;
    return true;
}
static inline bool ku_sj_clone_array(KuGuardStringArray src, KuGuardStringArray *empty) {
    KuGuardStringArray a = {0};
    if (!ku_sj_new_array(src.len, &a)) return false;
    for (size_t i = 0; i < src.len; ++i) {
        if (!ku_sj_clone_str(src.data[i], &a.data[i])) {
            ku_sj_drop_array(&a);
            return false;
        }
    }
    *empty = a;
    return true;
}
static inline KuBootstrapResultNull ku_sj_bounds(int64_t i, size_t n) {
    char buffer[160];
    int count = snprintf(buffer, sizeof(buffer),
        "array/index_out_of_bounds: index %lld out of bounds for length %zu", (long long)i, n);
    if (count < 0 || (size_t)count >= sizeof(buffer)) return ku_sj_error("array", "index_out_of_bounds", "array index out of bounds");
    KuProjectionString message = {(uint8_t *)buffer, (size_t)count, sizeof(buffer), KU_PROJECTION_STRING_OWNED};
    KuBootstrapResultNull result = ku_sj_error("array", "index_out_of_bounds", "");
    if (!ku_sj_clone_str(message, &result.error.message)) return ku_sj_oom();
    return result;
}

/* Retain the native backend's escaping rules. Other C0 controls, including
 * backspace and form-feed, use six-byte lowercase JSON Unicode escapes. */
static inline uint8_t ku_sj_escape(uint8_t c) {
    switch (c) {
        case '"': case '\\': return c;
        case '\n': return 'n';
        case '\r': return 'r';
        case '\t': return 't';
        default: return 0;
    }
}
static inline KuBootstrapResultNull ku_sj_encode(
    const KuProjectionString *items, size_t n, bool array, KuProjectionString *empty) {
    if ((!array && n != 1) || (n && !items))
        return ku_sj_error("json", "stringify_error", "invalid string layout");
    KuBootstrapResultNull limit = ku_sj_error("json", "stringify_error", "json.stringify output is too large");
    if (n > KU_SJ_MAX_OUTPUT / 2) return limit;
    size_t size = (array ? 2 : 0) + (n ? n - 1 : 0) + 2 * n;
    if (size > KU_SJ_MAX_OUTPUT) return limit;
    for (size_t i = 0; i < n; ++i) {
        const KuProjectionString s = items[i];
        if (s.len > KU_SJ_MAX_OUTPUT - size) return limit;
        if (!ku_fs_utf8_valid(s.ptr, s.len))
            return ku_sj_error("json", "stringify_error", "invalid utf-8 in json string");
        for (size_t j = 0; j < s.len; ++j) {
            uint8_t c = s.ptr[j];
            size += ku_sj_escape(c) ? 2 : c < 0x20 ? 6 : 1;
            if (size > KU_SJ_MAX_OUTPUT) return limit;
        }
    }
    uint8_t *bytes = malloc(size);
    if (!bytes) return ku_sj_oom();
    size_t pos = 0;
    if (array) bytes[pos++] = '[';
    for (size_t i = 0; i < n; ++i) {
        if (i) bytes[pos++] = ',';
        bytes[pos++] = '"';
        const KuProjectionString s = items[i];
        for (size_t j = 0; j < s.len; ++j) {
            uint8_t c = s.ptr[j], escaped = ku_sj_escape(c);
            if (escaped) {
                bytes[pos++] = '\\';
                bytes[pos++] = escaped;
            } else if (c < 0x20) {
                static const uint8_t hex[] = "0123456789abcdef";
                bytes[pos++] = '\\'; bytes[pos++] = 'u';
                bytes[pos++] = '0'; bytes[pos++] = '0';
                bytes[pos++] = hex[c >> 4]; bytes[pos++] = hex[c & 15];
            } else bytes[pos++] = c;
        }
        bytes[pos++] = '"';
    }
    if (array) bytes[pos++] = ']';
    *empty = (KuProjectionString){bytes, pos, size, KU_PROJECTION_STRING_OWNED};
    return (KuBootstrapResultNull){.ok=true};
}
#endif
