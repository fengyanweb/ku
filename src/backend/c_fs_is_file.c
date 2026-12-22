static bool ku_fs_is_file(KuString path) {
  KuFsNativeChar *native = ku_fs_native_path(path, NULL, "", "");
  if (!native) return false;
#if defined(_WIN32)
  DWORD attrs = GetFileAttributesW(native);
  bool regular = attrs != INVALID_FILE_ATTRIBUTES &&
                 !(attrs & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_REPARSE_POINT));
#else
  struct stat st;
  bool regular = !lstat(native, &st) && S_ISREG(st.st_mode);
#endif
  free(native);
  return regular;
}
