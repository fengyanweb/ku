static KuString ku_task_text_replace(KuTaskAdapterHostV1* host,KuString text,KuString sep,KuString replacement) {
  KuTaskTextSearch search={0};
  uint8_t* data=NULL;
  size_t bytes=0;
  if(sep.len<=text.len && !ku_task_text_prepare(host,sep,&search))goto fail;
  for(unsigned pass=0;pass<2;pass++){
    size_t from=0,at=0;
    search.from=0;
    for(;;){
      size_t end;
      bool final;
      if(!sep.len){
        if(ku_task_text_interrupted(host,from))goto fail;
        end=search.from;
        final=false;
      }else{
        int match=ku_task_text_next(host,text,sep,&search);
        if(match<0)goto fail;
        final=!match;
        end=final ? text.len:search.from-sep.len;
      }
      size_t n=end-from,added=final ? 0:replacement.len;
      if(n>SIZE_MAX-at || added>SIZE_MAX-at-n)goto limit;
      if(pass){
        if(at+n+added>bytes)goto limit;
        if(n)memcpy(data+at,text.ptr+from,n);
        if(added)memcpy(data+at+n,replacement.ptr,added);
      }
      at+=n+added;
      if(final || (!sep.len && end==text.len))break;
      from=search.from;
      if(!sep.len){
        ++search.from;
        while(search.from<text.len && (text.ptr[search.from]&0xc0)==0x80)++search.from;
      }
    }
    if(!pass){
      if(!at)goto fail;
      bytes=at;
      data=(uint8_t*)__ku_task_sync_malloc(bytes);
      if(!data)goto fail;
    }
  }
  free(search.prefix);
  return (KuString){data,bytes,bytes,KU_STRING_OWNED};
limit:
  __ku_task_sync_allocation.status=KU_TASK_DRIVER_LIMIT;
fail:
  free(search.prefix);
  free(data);
  return (KuString){0};
}
