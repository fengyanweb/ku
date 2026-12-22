static bool ku_fs_raw_kind(const KuFsNativeChar *path, bool dir) {
  if (!path) return false;
#if defined(_WIN32)
  DWORD attrs=GetFileAttributesW(path);
  return attrs!=INVALID_FILE_ATTRIBUTES && !(attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE))
      && (!!(attrs & FILE_ATTRIBUTE_DIRECTORY)==dir);
#else
  struct stat st;
  return !lstat(path,&st) && (dir ? S_ISDIR(st.st_mode) : S_ISREG(st.st_mode));
#endif
}

static bool ku_fs_sep(KuFsNativeChar c) {
#if defined(_WIN32)
  return c=='/' || c=='\\';
#else
  return c=='/';
#endif
}

/* lstat("link/.") and lstat("link/") follow link. Inspect the last real
 * component instead, preserving roots and the caller's original spelling. */
static bool ku_fs_kind(KuFsNativeChar *path, bool dir) {
  if (!path || !dir) return ku_fs_raw_kind(path,dir);
#if defined(_WIN32)
  size_t end=wcslen(path);
  size_t root=end>=3 && path[1]==':' && ku_fs_sep(path[2]) ? 3 : 1;
#else
  size_t end=strlen(path);
  size_t root=1;
#endif
  while (end>root) {
    if (ku_fs_sep(path[end-1])) --end;
    else if (path[end-1]=='.' && ku_fs_sep(path[end-2])) --end;
    else break;
  }
  KuFsNativeChar saved=path[end];
  path[end]=0;
  bool ok=ku_fs_raw_kind(path,true);
  path[end]=saved;
  return ok;
}

static bool ku_fs_is_dir(KuString path) {
  KuFsNativeChar *native=path.len ? ku_fs_native_path(path,NULL,"","") : NULL;
  bool ok=ku_fs_kind(native,true);
  free(native);
  return ok;
}

static KuError ku_fs_op_error(void) {
  KuError err={0};
  ku_fs_set_error(&err,"operation_failed","invalid path, object kind, size, conflict or filesystem error");
  return err;
}
