#ifndef KU_RUN_TAPE
#define KU_RUN_TAPE
#include <stdint.h>
int ku_tape_begin(int mode);
int ku_tape_push(int64_t group, const char *key, const char *text);
int ku_tape_reset(int mode);
char *ku_tape_next(int hint);
void ku_tape_release(char *text);
int ku_tape_stage(const char *text);
int ku_tape_close(int commit, const char *path);
#endif
