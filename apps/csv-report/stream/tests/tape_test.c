// Compile with ../spool/src/tape.c and ../../../file-stream/src/fileblock.c.
// Use a fresh ordinary directory. argv[1] names a new test file there.
#include "tape.h"
#include "fileblock.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#ifndef _WIN32
#include <sys/resource.h>
#endif

static void block_boundary(const char *path) {
    // A CR at the first buffer boundary inside a quoted field must not cause
    // the lookahead byte to be skipped when the record spans four buffers.
    FILE *sink = fopen(path, "wbx");
    assert(sink);
    const size_t n = 4 * 65536;
    char *data = malloc(n+2);
    assert(data);
    memset(data, 'a', n+2);
    data[0] = '"';
    data[65535] = '\r';
    data[65536] = 'b';
    data[n-2] = '"';
    data[n-1] = '\r';
    data[n] = 'c';
    data[n+1] = '\n';
    assert(fwrite(data, 1, n+2, sink)==n+2);
    assert(!fclose(sink));
    assert(!ku_fileblock_read(path, 0, n+2, 1));
    char *head = ku_fileblock_read(path, 0, n+2, 2);
    assert(head && strlen(head)==n && !memcmp(head, data, n));
    ku_fileblock_release(head);
    char *tail = ku_fileblock_read(path,n,n+2,2);
    assert(tail && !strcmp(tail,"c\n"));
    ku_fileblock_release(tail);
    free(data);
}

int main(int argc, char **argv) {
    assert(argc==2);
    block_boundary(argv[1]);
#ifndef _WIN32
    // Restrict only this test process while opening its first scratch file.
    struct rlimit normal, denied;
    assert(!getrlimit(RLIMIT_NOFILE, &normal));
    denied = normal;
    denied.rlim_cur = 0;
    assert(!setrlimit(RLIMIT_NOFILE, &denied));
    int failed = ku_tape_begin(1);
    assert(!setrlimit(RLIMIT_NOFILE, &normal));
    assert(failed == 2);
    assert(ku_tape_close(0,"")==0);
#endif
    assert(ku_tape_begin(-1)!=0);
    assert(ku_tape_begin(1)==0);
    assert(ku_tape_begin(1)!=0);
    assert(ku_tape_push(-1, "1", "x\n")!=0);
    assert(ku_tape_push(0, "NaN", "x\n")!=0);
    assert(ku_tape_push(0, "3", "a\nb\n")!=0);
    assert(ku_tape_close(0,"")==0);
    assert(ku_tape_close(0,"")==0);
    for (int repeat=0; repeat<3; ++repeat) {
        assert(ku_tape_begin(1)==0);
        for (int i=0; i<70000; ++i) {
            assert(ku_tape_push(i%2, "1", i%2 ? "z\n" : "a\n")==0);
        }
        for (int sorted=0; sorted<2; ++sorted) {
            assert(ku_tape_reset(sorted)==0);
            assert(ku_tape_push(0,"1","x\n")!=0);
            int count = 0;
            for (;;) {
                char *s = ku_tape_next(65536);
                assert(s);
                size_t size = strlen(s);
                assert(size%2==0);
                for (size_t i=0; i<size; i+=2) {
                    int second = sorted ? count>=35000 : count%2;
                    assert(s[i]==(second ? 'z' : 'a') && s[i+1]=='\n');
                    ++count;
                }
                ku_tape_release(s);
                if (!size) break;
            }
            assert(count==70000);
        }
        assert(ku_tape_reset(1)!=0);
        assert(ku_tape_stage("never overwrite")==0);
        assert(ku_tape_close(1,argv[1])==4);
        char *tail = ku_fileblock_read(argv[1],262144,262146,2);
        assert(tail && !strcmp(tail,"c\n"));
        ku_fileblock_release(tail);
    }
    assert(!remove(argv[1]));
    puts("PASS spool cleanup, replay, record boundaries, no overwrite");
}
