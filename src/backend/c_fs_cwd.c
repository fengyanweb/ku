static KuResult_str ku_fs_cwd(void) {
  KuError error = {0};
  uint8_t *buf = (uint8_t*)malloc(KU_FS_MAX_PATH_BYTES+1);
  size_t len = 0;
  if (buf) {
#if defined(_WIN32)
    wchar_t *wide = (wchar_t*)malloc((KU_FS_MAX_PATH_BYTES+1)*sizeof(wchar_t));
    DWORD n = wide ? GetCurrentDirectoryW((DWORD)KU_FS_MAX_PATH_BYTES+1,wide) : 0;
    if (n && n<=KU_FS_MAX_PATH_BYTES)
      len=(size_t)WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,wide,(int)n,(char*)buf,(int)KU_FS_MAX_PATH_BYTES,NULL,NULL);
    free(wide);
#else
    if (getcwd((char*)buf,KU_FS_MAX_PATH_BYTES+1)) len=strlen((char*)buf);
#endif
  }
  if (len && ku_fs_utf8_valid(buf,len))
    return (KuResult_str){true,{buf,len,KU_FS_MAX_PATH_BYTES+1,KU_STRING_OWNED},{0}};
  free(buf);
  ku_fs_set_error(&error,"cwd_failed","working directory unavailable, too long or not UTF-8");
  return (KuResult_str){false,{0},error};
}
