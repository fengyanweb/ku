#if !defined(_WIN32)
#include <fcntl.h>
#endif
/* Read through a non-following handle. A failed or oversized read must never
 * publish a prefix. Copy bytes, including embedded zeros and invalid UTF-8. */
static bool ku_fs_copy_read(const KuFsNativeChar *src, uint8_t **out, size_t *len) {
#if defined(_WIN32)
  HANDLE file=CreateFileW(src,GENERIC_READ,FILE_SHARE_READ,NULL,OPEN_EXISTING,
                          FILE_FLAG_OPEN_REPARSE_POINT,NULL);
  if (file==INVALID_HANDLE_VALUE) return false;
  BY_HANDLE_FILE_INFORMATION info;
  bool ok=GetFileType(file)==FILE_TYPE_DISK && GetFileInformationByHandle(file,&info)
    && !(info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY))
    && !info.nFileSizeHigh && info.nFileSizeLow<=KU_FS_MAX_IO_BYTES;
  size_t n=ok ? (size_t)info.nFileSizeLow : 0;
#else
  int file=open(src,O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC);
  if (file<0) return false;
  struct stat info;
  bool ok=fstat(file,&info)==0 && S_ISREG(info.st_mode) && info.st_size>=0 &&
          (uintmax_t)info.st_size<=KU_FS_MAX_IO_BYTES;
  size_t n=ok ? (size_t)info.st_size : 0;
#endif
  if (ok) *out=(uint8_t*)malloc(n+1);
  ok=ok && *out!=NULL;
  while (ok && *len<=n) {
#if defined(_WIN32)
    DWORD got=0;
    if (!ReadFile(file,*out+*len,(DWORD)(n+1-*len),&got,NULL)) { ok=false; break; }
#else
    ssize_t got=read(file,*out+*len,n+1-*len);
    if (got<0 && errno==EINTR) continue;
    if (got<0) { ok=false; break; }
#endif
    if (!got) break;
    *len+=(size_t)got;
  }
#if defined(_WIN32)
  return CloseHandle(file) && ok && *len==n;
#else
  return close(file)==0 && ok && *len==n;
#endif
}
static KuResult_null ku_fs_copy_new(KuString p, KuString q) {
  KuFsNativeChar *src=p.len ? ku_fs_native_path(p,NULL,"","") : NULL;
  KuOutputFile file={0};
  if (q.len) file.dst=ku_fs_native_path(q,NULL,"","");
  uint8_t *data=NULL;
  size_t size=0;
  bool ok=file.dst && ku_fs_kind(src,false) && ku_out_missing(file.dst)
      && ku_fs_copy_read(src,&data,&size)
      && ku_out_stage(&file,(KuString){data,size,size+1,KU_STRING_OWNED})
      && ku_out_commit(file);
  if (file.staged && !ku_out_cleanup(file)) ok=false;
  free(data); free(file.dst); free(file.tmp); free(src);
  return (KuResult_null){ok,0,ok ? (KuError){0} : ku_fs_op_error()};
}
