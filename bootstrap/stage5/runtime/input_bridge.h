#define KU_INPUT_SCOPE static
#include "input.c"
#undef KU_INPUT_SCOPE
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct { uint8_t *ptr; size_t len; size_t capacity; uint8_t storage; } KuProjectionString;
typedef struct { KuProjectionString domain, code, message; } KuBootstrapError;
typedef struct {
    bool ok;
    KuProjectionString value;
    KuBootstrapError error;
} KuBootstrapResult_KuProjectionString;


static KuProjectionString literal(const char *s) {
    return (KuProjectionString){(uint8_t *)s, strlen(s), 0, 0};
}

// Input owns the returned UTF-8 allocation. Transfer it once, even for empty lines.
static KuBootstrapResult_KuProjectionString read_line(const char *prompt, size_t length) {
    KuInputValue value = {0};
    int status = ku_input_read(prompt, length, NULL, NULL, NULL, 1, &value);
    if (!status) {
        return (KuBootstrapResult_KuProjectionString){
            .ok = true, .value = {value.bytes, value.len, value.len, 1}
        };
    }
    const char *code = "io_error", *message = "failed to read input or write its prompt";
    if (status == 1) {
        code = "eof";
        message = "input ended";
    } else if (status == 4) {
        code = "allocation_failed";
        message = "could not allocate input";
    }
    return (KuBootstrapResult_KuProjectionString){
        .error = {literal("input"), literal(code), literal(message)}
    };
}
