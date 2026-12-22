static KuResult_str ku_fs_temp(KuString parent, bool dir) {
  if (!ku_fs_is_dir(parent) || parent.len>KU_FS_MAX_PATH_BYTES-24) goto failed;
#if defined(_WIN32)
  if (parent.len==2 && parent.ptr[1]==':') goto failed;
#endif
  size_t cap=parent.len+25;
  uint8_t *s=(uint8_t*)malloc(cap);
  if (!s) goto failed;
  memcpy(s,parent.ptr,parent.len);
  size_t n=parent.len;
#if defined(_WIN32)
  if (s[n-1]!='/' && s[n-1]!='\\') s[n++]='\\';
  for (unsigned i=0;i<32;i++) {
    /* Exclusivity is provided by CREATE_NEW, never by the candidate name. */
    unsigned hi,lo;
    if (rand_s(&hi)!=0 || rand_s(&lo)!=0) break;
    int written=snprintf((char*)s+n,cap-n,".ku-%08x%08x",hi,lo);
    if (written!=20) break;
    KuString name={s,n+20,cap,KU_STRING_OWNED};
    wchar_t *path=ku_fs_native_path(name,NULL,"","");
    if (!path) break;
    bool created=false;
    if (dir) created=CreateDirectoryW(path,NULL)!=0;
    else {
      HANDLE h=CreateFileW(path,GENERIC_WRITE,0,NULL,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,NULL);
      if (h!=INVALID_HANDLE_VALUE) {
        created=CloseHandle(h)!=0;
        if (!created) (void)DeleteFileW(path);
      }
    }
    DWORD code=GetLastError();
    free(path);
    if (created) return (KuResult_str){true,name,{0}};
    if (code!=ERROR_ALREADY_EXISTS && code!=ERROR_FILE_EXISTS) break;
  }
#else
  if (s[n-1]!='/') s[n++]='/';
  memcpy(s+n,".ku-XXXXXX",11);
  KuString name={s,n+10,cap,KU_STRING_OWNED};
  char *path=ku_fs_native_path(name,NULL,"","");
  if (path) {
    bool created=false;
    if (dir) created=mkdtemp(path)!=NULL;
    else {
      int fd=mkstemp(path);
      if (fd>=0) {
        created=close(fd)==0;
        if (!created) (void)unlink(path);
      }
    }
    if (created) memcpy(s+n+4,path+strlen(path)-6,6);
    free(path);
    if (created) return (KuResult_str){true,name,{0}};
  }
#endif
  free(s);
failed:
  return (KuResult_str){false,{0},ku_fs_op_error()};
}
