static KuResult_null ku_fs_remove(KuString path, bool dir) {
  KuFsNativeChar *native=path.len ? ku_fs_native_path(path,NULL,"","") : NULL;
  bool ok=ku_fs_kind(native,dir);
  if (ok) {
#if defined(_WIN32)
    ok=dir ? RemoveDirectoryW(native)!=0 : DeleteFileW(native)!=0;
#else
    ok=dir ? rmdir(native)==0 : unlink(native)==0;
#endif
  }
  free(native);
  return (KuResult_null){ok,0,ok ? (KuError){0} : ku_fs_op_error()};
}
