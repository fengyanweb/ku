#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif
static KuResult_str ku_cli_env_error(const char *code, const char *msg) {
  return (KuResult_str){false,{0},ku_error_make(ku_string_static((const uint8_t*)"cli",3),
    ku_string_static((const uint8_t*)code,strlen(code)),ku_string_static((const uint8_t*)msg,strlen(msg)))};
}
static KuResult_str ku_cli_env(KuString key) {
  if (__ku_handler_deadline)
    return ku_cli_env_error("unavailable","read cli.env() in synchronous CLI setup");
  if (!key.len || key.len>4096 || !ku_fs_path_valid(key) || memchr(key.ptr,'=',key.len))
    return ku_cli_env_error("invalid_name","invalid environment variable name");
  uint8_t *copy = NULL;
  size_t len = 0;
#if defined(_WIN32)
  wchar_t name[4097];
  int n = MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,(const char*)key.ptr,(int)key.len,name,4096);
  if (!n) return ku_cli_env_error("invalid_name","invalid environment variable name");
  name[n]=0;
  SetLastError(ERROR_SUCCESS);
  DWORD cap = GetEnvironmentVariableW(name,NULL,0);
  if (!cap && GetLastError()==ERROR_ENVVAR_NOT_FOUND)
    return ku_cli_env_error("not_found","environment variable is absent");
  if (cap>65537) goto invalid;
  if (!cap) cap=1;
  wchar_t *wide = (wchar_t*)malloc(cap*sizeof(wchar_t));
  if (!wide) goto oom;
  SetLastError(ERROR_SUCCESS);
  DWORD got=GetEnvironmentVariableW(name,wide,cap);
  if (got>=cap || (!got && GetLastError()!=ERROR_SUCCESS)) { free(wide); goto invalid; }
  int bytes=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,wide,(int)got+1,NULL,0,NULL,NULL);
  if (bytes<=0 || bytes>65537) { free(wide); goto invalid; }
  copy=(uint8_t*)malloc((size_t)bytes);
  if (!copy) { free(wide); goto oom; }
  int actual=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,wide,(int)got+1,(char*)copy,bytes,NULL,NULL);
  free(wide);
  if (actual!=bytes) { free(copy); goto invalid; }
  len=(size_t)bytes-1;
#else
  char name[4097];
  memcpy(name,key.ptr,key.len);
  name[key.len]=0;
  const char *value=getenv(name);
  if (!value) return ku_cli_env_error("not_found","environment variable is absent");
  len=strnlen(value,65537);
  if (len>65536 || !ku_fs_utf8_valid((const uint8_t*)value,len)) goto invalid;
  copy=(uint8_t*)malloc(len+1);
  if (!copy) goto oom;
  memcpy(copy,value,len+1);
#endif
  return (KuResult_str){true,{copy,len,len+1,KU_STRING_OWNED},{0}};
invalid:
  return ku_cli_env_error("invalid_value","environment value exceeds 65536 bytes or is not UTF-8");
oom:
  return ku_cli_env_error("allocation_failed","cannot allocate environment value");
}
