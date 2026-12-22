#ifndef KU_FILEBLOCK_H
#define KU_FILEBLOCK_H
#include <stdint.h>
char *ku_fileblock_read(const char *path, int64_t offset, int64_t size, int mode);
void ku_fileblock_release(char *text);
#endif
