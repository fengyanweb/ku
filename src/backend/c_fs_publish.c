// Only emitted for sync callers that request non-overwriting publication.
// A complete, closed sibling is linked into place. Never truncate a target,
// even if it appears after the initial conflict check.
typedef struct {
  KuFsNativeChar *dst, *tmp;
  bool staged;
} KuOutputFile;

#if defined(_WIN32)
static bool ku_out_missing(const wchar_t *path) {
  if (GetFileAttributesW(path) != INVALID_FILE_ATTRIBUTES) return false;
  return GetLastError() == ERROR_FILE_NOT_FOUND;
}
static bool ku_out_rollback(KuOutputFile f) {
  HANDLE a = CreateFileW(f.tmp, FILE_READ_ATTRIBUTES, FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,
                          NULL, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, NULL);
  HANDLE b = CreateFileW(f.dst, FILE_READ_ATTRIBUTES|DELETE, FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,
                          NULL, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, NULL);
  BY_HANDLE_FILE_INFORMATION x, y;
  FILE_DISPOSITION_INFO remove = { TRUE };
  bool ok = a != INVALID_HANDLE_VALUE && b != INVALID_HANDLE_VALUE &&
    GetFileInformationByHandle(a,&x) && GetFileInformationByHandle(b,&y) &&
    x.dwVolumeSerialNumber == y.dwVolumeSerialNumber &&
    x.nFileIndexHigh == y.nFileIndexHigh && x.nFileIndexLow == y.nFileIndexLow &&
    SetFileInformationByHandle(b,FileDispositionInfo,&remove,sizeof(remove));
  if (a != INVALID_HANDLE_VALUE) CloseHandle(a);
  if (b != INVALID_HANDLE_VALUE) CloseHandle(b);
  return ok;
}
static bool ku_out_stage(KuOutputFile *f, KuString data) {
  size_t n = wcslen(f->dst);
  while (n && f->dst[n-1] != L'\\' && f->dst[n-1] != L'/') --n;
  f->tmp = (wchar_t*)malloc((n + 80) * sizeof(wchar_t));
  if (!f->tmp) return false;
  memcpy(f->tmp, f->dst, n * sizeof(wchar_t));
  for (unsigned i=0;i<32;++i) {
    if (swprintf(f->tmp+n,80,L".ku-%lu-%llu-%u.tmp",GetCurrentProcessId(),GetTickCount64(),i)<0)
      return false;
    HANDLE h = CreateFileW(f->tmp,GENERIC_WRITE,0,NULL,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,NULL);
    if (h == INVALID_HANDLE_VALUE) {
      if (GetLastError() == ERROR_FILE_EXISTS) continue;
      return false;
    }
    f->staged = true;
    DWORD done = 0;
    bool ok = (!data.len || (WriteFile(h,data.ptr,(DWORD)data.len,&done,NULL) && done==data.len)) && FlushFileBuffers(h);
    return CloseHandle(h) && ok;
  }
  return false;
}
static bool ku_out_commit(KuOutputFile f) { return CreateHardLinkW(f.dst,f.tmp,NULL)!=0; }
static bool ku_out_cleanup(KuOutputFile f) { return DeleteFileW(f.tmp)!=0; }
#else
static bool ku_out_missing(const char *path) {
  struct stat st;
  return lstat(path,&st)<0 && errno==ENOENT;
}
static bool ku_out_rollback(KuOutputFile f) {
  struct stat a,b;
  return !lstat(f.tmp,&a) && !lstat(f.dst,&b) && a.st_dev==b.st_dev && a.st_ino==b.st_ino && !unlink(f.dst);
}
static bool ku_out_stage(KuOutputFile *f, KuString data) {
  const char *slash = strrchr(f->dst,'/');
  size_t n = slash ? (size_t)(slash-f->dst)+1 : 0;
  f->tmp = (char*)malloc(n+sizeof(".ku-XXXXXX"));
  if (!f->tmp) return false;
  memcpy(f->tmp, f->dst, n);
  memcpy(f->tmp+n, ".ku-XXXXXX", sizeof(".ku-XXXXXX"));
  int fd = mkstemp(f->tmp);
  if (fd<0) return false;
  f->staged = true;
  size_t offset = 0;
  while (offset<data.len) {
    ssize_t nwrite = write(fd,data.ptr+offset,data.len-offset);
    if (nwrite<0 && errno==EINTR) continue;
    if (nwrite<=0) break;
    offset+=(size_t)nwrite;
  }
  bool ok = offset==data.len && !fsync(fd);
  return !close(fd) && ok;
}
static bool ku_out_commit(KuOutputFile f) { return link(f.tmp,f.dst)==0; }
static bool ku_out_cleanup(KuOutputFile f) { return unlink(f.tmp)==0; }
#endif

static KuResult_null ku_fs_publish(KuString p,KuString a,KuString q,KuString b,size_t count) {
  KuOutputFile files[2] = {0};
  KuString paths[] = {p,q}, contents[] = {a,b};
  KuError err = {0};
  const char *message = NULL;
  for (size_t i=0; i<count; ++i) {
    if (contents[i].len>KU_FS_MAX_IO_BYTES || !ku_fs_utf8_valid(contents[i].ptr,contents[i].len)) {
      message="output exceeds 1000000 bytes or is not UTF-8"; break;
    }
    files[i].dst=ku_fs_native_path(paths[i],&err,"publish_failed","invalid output path");
    if (!files[i].dst || !ku_out_missing(files[i].dst)) {
      message="output exists or is inaccessible; choose a new path"; break;
    }
  }
  for (size_t i=0; !message && i<count; ++i) {
    if (!ku_out_stage(&files[i],contents[i])) message="cannot write temporary output in target directory";
  }
  for (size_t i=0; !message && i<count; ++i) {
    if (!ku_out_commit(files[i])) {
      message="output conflict or hard links unavailable";
      if (i && !ku_out_rollback(files[0])) message="output conflict; could not roll back first output";
    }
  }
  for (size_t i=0; i<count; ++i) {
    if (files[i].staged && !ku_out_cleanup(files[i])) message="cannot clean up temporary output";
    free(files[i].dst); free(files[i].tmp);
  }
  if (message) ku_fs_set_error(&err,"publish_failed",message);
  return (KuResult_null){ !message,0,err };
}
