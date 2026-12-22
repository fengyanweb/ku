#ifndef KU_BOOTSTRAP_NUMERIC_H
#define KU_BOOTSTRAP_NUMERIC_H

#include <float.h>
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "checked_int.h"
#include "dtoa.h"

_Static_assert(sizeof(double) == 8 && FLT_RADIX == 2 && DBL_MANT_DIG == 53
               && DBL_MAX_EXP == 1024 && DBL_MIN_EXP == -1021,
               "Ku float requires binary64");

/* This leaf runtime is only for the bootstrap scalar IR. All operands are
 * values without owners. No heap, global state, tasks, or user callbacks. */
typedef struct {
#ifdef KU_NUM_TEXT
    /* Text holds a static byte span or the original scalar and its tag.
     * Only the display sinks need temporary storage. */
    enum { KU_N_INT, KU_N_FLOAT, KU_N_BOOL, KU_N_NULL, KU_N_TEXT } tag, source;
    union {
        int64_t i;
        double f;
        bool b;
        struct { const uint8_t *data; size_t len; } s;
    } as;
#else
    enum { KU_N_INT, KU_N_FLOAT, KU_N_BOOL, KU_N_NULL } tag;
    union { int64_t i; double f; bool b; } as;
#endif
} KuNum;

static inline KuNum ku_n_null(void) {
    return (KuNum){ .tag = KU_N_NULL };
}
static inline KuNum ku_n_i(int64_t x) {
    return (KuNum){ .tag = KU_N_INT, .as.i = x };
}
static inline KuNum ku_n_f(double x) {
    return (KuNum){ .tag = KU_N_FLOAT, .as.f = x };
}
static inline KuNum ku_n_b(bool x) {
    return (KuNum){ .tag = KU_N_BOOL, .as.b = x };
}

static inline _Noreturn void ku_n_fail(const char *message) {
    fprintf(stderr, "%s\n", message);
    exit(1);
}

#ifdef KU_NUM_TEXT
/* The emitter supplies file-lifetime bytes. Do not pass an automatic array. */
static inline KuNum ku_n_s(const uint8_t *data, size_t len) {
    if (!data && len != 0) ku_n_fail("invalid text span");
    return (KuNum){ .tag = KU_N_TEXT, .source = KU_N_TEXT, .as.s = {data, len} };
}

static inline KuNum ku_n_str(KuNum x) {
    if (x.tag != KU_N_TEXT) {
        x.source = x.tag;
        x.tag = KU_N_TEXT;
    }
    return x;
}

/* Returned bytes are static or belong to the caller's scratch buffer.
 * They never escape an equality test or print operation. */
static inline const uint8_t *ku_n_text_bytes(KuNum x, char scratch[KU_DTOA_TEXT_CAP],
                                              size_t *len) {
    switch (x.source) {
    case KU_N_TEXT:
        *len = x.as.s.len;
        return x.as.s.data;
    case KU_N_NULL:
        *len = 4;
        return (const uint8_t *)"null";
    case KU_N_BOOL:
        *len = x.as.b ? 4 : 5;
        return (const uint8_t *)(x.as.b ? "true" : "false");
    case KU_N_FLOAT:
        *len = __ku_display_digits(x.as.f, scratch);
        return (const uint8_t *)scratch;
    case KU_N_INT: {
        int n = snprintf(scratch, KU_DTOA_TEXT_CAP, "%lld", (long long)x.as.i);
        if (n < 0 || (size_t)n >= KU_DTOA_TEXT_CAP) ku_n_fail("integer formatting failed");
        *len = (size_t)n;
        return (const uint8_t *)scratch;
    }
    }
    ku_n_fail("invalid text source");
}
#endif

static inline KuNum ku_n_widen(KuNum x) {
    if (x.tag == KU_N_FLOAT) return x;
    if (x.tag == KU_N_INT) return ku_n_f((double)x.as.i);
    ku_n_fail("expected numeric operands");
}

static inline bool ku_n_truth(KuNum x) {
    if (x.tag != KU_N_BOOL) ku_n_fail("expected bool");
    return x.as.b;
}

static inline KuNum ku_n_checked(uint32_t status, int64_t result) {
    if (status == KU_INT_DIV_ZERO) ku_n_fail("division by zero");
    if (status != KU_INT_OK) ku_n_fail("integer overflow");
    return ku_n_i(result);
}

static inline KuNum ku_n_neg(KuNum x) {
    if (x.tag == KU_N_FLOAT) return ku_n_f(-x.as.f);
    if (x.tag != KU_N_INT) ku_n_fail("expected numeric operands");
    int64_t result = 0;
    uint32_t status = ku_int_neg(x.as.i, &result);
    return ku_n_checked(status, result);
}

/* Preserve checked i64 operations on two integer payloads even when their
 * static type also admits floats. Never execute an unchecked signed operation. */
#define KU_N_BINARY(name, op) \
    static inline KuNum ku_n_##name(KuNum a, KuNum b) { \
        if (a.tag == KU_N_INT && b.tag == KU_N_INT) { \
            int64_t result = 0; \
            uint32_t status = ku_int_##name(a.as.i, b.as.i, &result); \
            return ku_n_checked(status, result); \
        } \
        return ku_n_f(ku_n_widen(a).as.f op ku_n_widen(b).as.f); \
    }

KU_N_BINARY(add, +)
KU_N_BINARY(sub, -)
KU_N_BINARY(mul, *)
#undef KU_N_BINARY

static inline KuNum ku_n_div(KuNum a, KuNum b) {
    if (a.tag == KU_N_INT && b.tag == KU_N_INT) {
        int64_t result = 0;
        uint32_t status = ku_int_div(a.as.i, b.as.i, &result);
        return ku_n_checked(status, result);
    }
    double left = ku_n_widen(a).as.f;
    double right = ku_n_widen(b).as.f;
    if (right == 0.0) ku_n_fail("division by zero");
    return ku_n_f(left / right);
}

static inline KuNum ku_n_rem(KuNum a, KuNum b) {
    if (a.tag != KU_N_INT || b.tag != KU_N_INT) {
        ku_n_fail("type error: '%' expects int operands");
    }
    int64_t result = 0;
    uint32_t status = ku_int_rem(a.as.i, b.as.i, &result);
    return ku_n_checked(status, result);
}

/* Mixed ordering widens the integer as the language specifies. Equality
 * compares tags first. In particular, a numeric union preserves 1 vs 1.0. */
#define KU_N_COMPARE(name, op) \
    static inline KuNum ku_n_##name(KuNum a, KuNum b) { \
        if (a.tag == KU_N_INT && b.tag == KU_N_INT) return ku_n_b(a.as.i op b.as.i); \
        return ku_n_b(ku_n_widen(a).as.f op ku_n_widen(b).as.f); \
    }

KU_N_COMPARE(lt, <)
KU_N_COMPARE(le, <=)
KU_N_COMPARE(gt, >)
KU_N_COMPARE(ge, >=)
#undef KU_N_COMPARE

static inline KuNum ku_n_eq(KuNum a, KuNum b) {
    if (a.tag != b.tag) return ku_n_b(false);
    switch (a.tag) {
    case KU_N_NULL: return ku_n_b(true);
    case KU_N_INT: return ku_n_b(a.as.i == b.as.i);
    case KU_N_FLOAT: return ku_n_b(a.as.f == b.as.f);
    case KU_N_BOOL: return ku_n_b(a.as.b == b.as.b);
#ifdef KU_NUM_TEXT
    case KU_N_TEXT: {
        char left[KU_DTOA_TEXT_CAP], right[KU_DTOA_TEXT_CAP];
        size_t n, m;
        const uint8_t *p = ku_n_text_bytes(a, left, &n);
        const uint8_t *q = ku_n_text_bytes(b, right, &m);
        return ku_n_b(n == m && (n == 0 || memcmp(p, q, n) == 0));
    }
#endif
    }
    ku_n_fail("invalid numeric tag");
}

static inline KuNum ku_n_ne(KuNum a, KuNum b) {
    return ku_n_b(!ku_n_truth(ku_n_eq(a, b)));
}

static inline void ku_n_print(KuNum x, bool newline) {
    bool ok = false;
    switch (x.tag) {
    case KU_N_NULL:
        ok = fputs("null", stdout) != EOF;
        break;
    case KU_N_INT:
        ok = printf("%lld", (long long)x.as.i) >= 0;
        break;
    case KU_N_BOOL:
        ok = fputs(x.as.b ? "true" : "false", stdout) != EOF;
        break;
    case KU_N_FLOAT: {
        char text[KU_DTOA_TEXT_CAP];
        size_t length = __ku_display_digits(x.as.f, text);
        ok = fwrite(text, 1, length, stdout) == length;
        break;
    }
#ifdef KU_NUM_TEXT
    case KU_N_TEXT: {
        char scratch[KU_DTOA_TEXT_CAP];
        size_t n;
        const uint8_t *bytes = ku_n_text_bytes(x, scratch, &n);
        ok = n == 0 || fwrite(bytes, 1, n, stdout) == n;
        break;
    }
#endif
    default:
        ku_n_fail("invalid numeric tag");
    }
    if (!ok || (newline && fputc('\n', stdout) == EOF) || fflush(stdout) == EOF) {
        ku_n_fail("output write failed");
    }
}

#endif
