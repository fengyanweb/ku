/* One pass over Unicode scalars. Only build a dynamic message on error. */
static KuResult_str ku_task_text_slice(KuTaskAdapterHostV1* host,KuString s,int64_t start,int64_t end) {
  size_t i=0,n=0,first=0;
  char buf[112];
  KuString error={0};
  if(start<0 || end<0) {
    error=ku_string_static((const uint8_t*)"string.slice indexes must be >= 0",33);
  } else if(start>end) {
    error=ku_string_static((const uint8_t*)"string.slice start must be <= end",33);
  } else {
    while(n<(uint64_t)end && i<s.len){
      if(!(n&1023u) && host && ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE)
        return (KuResult_str){0};
      ++i; while(i<s.len && (s.ptr[i]&0xc0)==0x80) ++i;
      if(++n==(uint64_t)start) first=i;
    }
    if(n==(uint64_t)end){
      if(i==first)return (KuResult_str){.ok=true};
      uint8_t* p=(uint8_t*)__ku_task_sync_malloc(i-first);
      if(!p)return (KuResult_str){0};
      memcpy(p,s.ptr+first,i-first);
      return (KuResult_str){.ok=true,.value=(KuString){p,i-first,i-first,KU_STRING_OWNED}};
    }
    int used=snprintf(buf,sizeof(buf),"string.slice end %lld out of bounds for length %zu",(long long)end,n);
    if(used<=0 || (size_t)used>=sizeof(buf)){__ku_task_sync_allocation.status=KU_TASK_DRIVER_INVALID_STATE; return (KuResult_str){0};}
    uint8_t* p=(uint8_t*)__ku_task_sync_malloc((size_t)used);
    if(!p)return (KuResult_str){0};
    memcpy(p,buf,(size_t)used);
    error=(KuString){p,(size_t)used,(size_t)used,KU_STRING_OWNED};
  }
  return (KuResult_str){false,(KuString){0},ku_error_make(ku_string_static((const uint8_t*)"string",6),ku_string_static((const uint8_t*)"slice_error",11),error)};
}
