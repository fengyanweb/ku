static KuResult_int ku_fs_metadata(KuString path, bool size) {
  KuFsNativeChar *native = ku_fs_native_path(path, NULL, "", "");
  bool ok = false;
  int64_t value = 0;
  if (native) {
#if defined(_WIN32)
    WIN32_FILE_ATTRIBUTE_DATA info;
    if (GetFileAttributesExW(native, GetFileExInfoStandard, &info) &&
        !(info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_REPARSE_POINT))) {
      if (size) {
        uint64_t n = ((uint64_t)info.nFileSizeHigh << 32) | info.nFileSizeLow;
        if (n <= INT64_MAX) { ok = true; value = (int64_t)n; }
      } else {
        uint64_t ticks = ((uint64_t)info.ftLastWriteTime.dwHighDateTime << 32) |
                         info.ftLastWriteTime.dwLowDateTime;
        value = (int64_t)(ticks / 10000000) - INT64_C(11644473600);
        ok = true;
      }
    }
#else
    struct stat st;
    if (!lstat(native, &st) && S_ISREG(st.st_mode) && st.st_size >= 0) {
      ok = true;
      value = size ? (int64_t)st.st_size : (int64_t)st.st_mtime;
    }
#endif
    free(native);
  }
  KuResult_int out = {.ok = ok, .value = value};
  if (!ok) ku_fs_set_error(&out.error, "operation_failed",
      "invalid path, object kind, size, conflict or filesystem error");
  return out;
}
