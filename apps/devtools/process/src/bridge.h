#include <stdint.h>

char* devtools_env(const char* name);
char* devtools_run(const char* program, const char* arguments, int64_t timeout_ms);
char* devtools_run_input(const char* program, const char* arguments, const char* input, int64_t timeout_ms);
void devtools_release(char* text);
