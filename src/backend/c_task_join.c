static KuString ku_task_text_join(KuTaskAdapterHostV1* host, KuArray_str parts, KuString sep) {
  size_t size=0;
  for(size_t i=0;i<parts.len;i++) {
    if(i && sep.len>SIZE_MAX-size) goto limit;
    if(i) size+=sep.len;
    if(parts.data[i].len>SIZE_MAX-size) goto limit;
    size+=parts.data[i].len;
  }
  if(!size)return (KuString){0};
  uint8_t* data=(uint8_t*)__ku_task_sync_malloc(size);
  if(!data)return (KuString){0};
  size_t at=0;
  for(size_t i=0;i<parts.len;i++){
    if((i&255u)==0 && host && ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) {
      free(data); return (KuString){0};
    }
    if(i && sep.len){memcpy(data+at,sep.ptr,sep.len);at+=sep.len;}
    if(parts.data[i].len){memcpy(data+at,parts.data[i].ptr,parts.data[i].len);at+=parts.data[i].len;}
  }
  return (KuString){data,size,size,KU_STRING_OWNED};
limit:
  __ku_task_sync_allocation.status=KU_TASK_DRIVER_LIMIT;
  return (KuString){0};
}
