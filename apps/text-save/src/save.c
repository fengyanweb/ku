// A single writer in a trusted directory. Never create a missing destination.
// Status 1 = destination, 2 = staging, 3 = write, 4 = changed or rename.
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE 1
#elif !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#define _FILE_OFFSET_BITS 64
#endif
#include "save.h"
#include <stdlib.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <wchar.h>

static int regular(HANDLE f) {
    BY_HANDLE_FILE_INFORMATION st;
    return GetFileType(f) == FILE_TYPE_DISK && GetFileInformationByHandle(f, &st)
        && st.nNumberOfLinks == 1 && !(st.dwFileAttributes &
        (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_READONLY));
}

static int store(const char *path, const char *text, size_t n, int append) {
    wchar_t name[32768];
    int len = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, name, 32768);
    if (len < 5 || len > 32720 || !wcschr(L"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz", name[0])
        || name[1] != L':' || (name[2] != L'\\' && name[2] != L'/') || wcschr(name+2,L':')) return 1;
    HANDLE file = CreateFileW(name, FILE_APPEND_DATA | FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (file == INVALID_HANDLE_VALUE) return 1;
    if (!regular(file)) { CloseHandle(file); return 1; }
    wchar_t tmp[32768];
    if (!append) {
        if (!CloseHandle(file)) return 1;
        for (int i = 0; i < 32; ++i) {
            if (swprintf(tmp,32768,L"%ls.ku-%lu-%d.tmp",name,GetCurrentProcessId(),i) < 0) return 2;
            file = CreateFileW(tmp, GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
            if (file != INVALID_HANDLE_VALUE) break;
            if (GetLastError() != ERROR_FILE_EXISTS) return 2;
        }
        if (file == INVALID_HANDLE_VALUE) return 2;
    }
    DWORD written = 0;
    int ok = !n || (WriteFile(file,text,(DWORD)n,&written,NULL) && written == n);
    if (ok && !append) ok = FlushFileBuffers(file) != 0;
    if (!CloseHandle(file)) ok = 0;
    if (append) return ok ? 0 : 3;
    if (ok && ReplaceFileW(name,tmp,NULL,0,NULL,NULL)) return 0;
    DeleteFileW(tmp);
    return ok ? 4 : 3;
}
#else
#include <sys/stat.h>
#include <unistd.h>
#include <fcntl.h>
#include <errno.h>

static int write_all(int fd, const char *text, size_t size) {
    while (size) {
        ssize_t n = write(fd,text,size);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return 0;
        size -= (size_t)n;
        text += n;
    }
    return 1;
}

static int store(const char *path, const char *text, size_t n, int append) {
    if (path[0] != '/' || path[1] == '/') return 1;
    struct stat before, current;
    if (lstat(path,&before) || !S_ISREG(before.st_mode) || before.st_nlink != 1 ||
        before.st_uid != geteuid() || !(before.st_mode & S_IWUSR)) return 1;
    int fd = open(path, O_WRONLY | O_APPEND | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
    if (fd < 0) return 1;
    if (fstat(fd,&current) || current.st_dev != before.st_dev || current.st_ino != before.st_ino) {
        close(fd);
        return 1;
    }
    if (append) {
        int ok = write_all(fd,text,n);
        return close(fd)==0 && ok ? 0 : 3;
    }
    if (close(fd)) return 1;
    size_t count = strlen(path) + sizeof(".ku-XXXXXX");
    char *temp = malloc(count);
    if (!temp) return 2;
    snprintf(temp,count,"%s.ku-XXXXXX",path);
    fd = mkstemp(temp);
    if (fd < 0) { free(temp); return 2; }
    int good = fcntl(fd,F_SETFD,FD_CLOEXEC)==0 && write_all(fd,text,n) && fsync(fd)==0;
    if (close(fd)) good = 0;
    int rc = good ? 4 : 3;
    if (good && !lstat(path,&current) && current.st_dev == before.st_dev &&
        current.st_ino == before.st_ino && current.st_nlink == 1 &&
        current.st_size == before.st_size && !rename(temp,path)) rc = 0;
    if (rc) unlink(temp);
    free(temp);
    return rc;
}
#endif

int ku_store_text(const char *path, const char *text, int append) {
    if (!path || !text || strlen(path)>32768 || strlen(text)>1000000 ||
        (append!=0 && append!=1)) return 1;
    return store(path,text,strlen(text),append);
}
