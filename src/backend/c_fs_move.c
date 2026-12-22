#if defined(__linux__)
#include <sys/syscall.h>
#include <fcntl.h>
#endif
static KuResult_null ku_fs_move_new(KuString p, KuString q) {
  KuFsNativeChar *src=p.len ? ku_fs_native_path(p,NULL,"","") : NULL;
  KuFsNativeChar *dst=q.len ? ku_fs_native_path(q,NULL,"","") : NULL;
  bool ok=false;
  if (dst && ku_fs_kind(src,false)) {
#if defined(_WIN32)
    ok=MoveFileExW(src,dst,0)!=0;
#elif defined(__APPLE__)
    ok=renamex_np(src,dst,RENAME_EXCL)==0;
#elif defined(__linux__) && defined(SYS_renameat2)
    ok=syscall(SYS_renameat2,AT_FDCWD,src,AT_FDCWD,dst,1u)==0; /* RENAME_NOREPLACE */
#endif
  }
  free(src); free(dst);
  return (KuResult_null){ok,0,ok ? (KuError){0} : ku_fs_op_error()};
}
