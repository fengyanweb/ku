#ifndef KU_STAGE5_HOST_H
#define KU_STAGE5_HOST_H
#include <stdint.h>

char *driver_executable(void);
char *driver_real(const char *path);
int driver_missing(const char *path);
int driver_publish(const char *from, const char *to);
char *driver_run(const char *packed, const char *cwd, const char *output, int seconds, int strict);
char *driver_lines(const char *path, int64_t offset);
int driver_append(const char *path, const char *data);
char *driver_sha256(const uint8_t *input, int64_t length);
void driver_free(char *value);
int driver_unlink(const char *path);
char *driver_file_digest(const char *path);
#endif
