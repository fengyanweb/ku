static KuResult_null ku_fs_mkdir(KuString path) {
  KuError err = {0};
  KuFsNativeChar *dir = ku_fs_native_path(path,&err,"mkdir_failed","invalid directory path");
  bool ok=false;
  if (dir && path.len) {
#if defined(_WIN32)
    ok = CreateDirectoryW(dir,NULL)!=0;
    if (!ok && GetLastError()==ERROR_ALREADY_EXISTS) {
      DWORD attrs=GetFileAttributesW(dir);
      ok=attrs!=INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY)!=0;
    }
#else
    struct stat st;
    ok = !mkdir(dir,0700) || (errno==EEXIST && !stat(dir,&st) && S_ISDIR(st.st_mode));
#endif
  }
  free(dir);
  if (!ok) ku_fs_set_error(&err,"mkdir_failed","cannot create directory");
  return (KuResult_null){ok,0,err};
}
