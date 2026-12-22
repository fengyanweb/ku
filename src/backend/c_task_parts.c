static bool ku_task_text_part(KuArray_str* result,size_t* count,KuString text,size_t start,size_t end) {
  if(*count>=10000u){__ku_task_sync_allocation.status=KU_TASK_DRIVER_LIMIT;return false;}
  if(result->data && end!=start){
    size_t n=end-start;
    uint8_t* p=(uint8_t*)__ku_task_sync_malloc(n);
    if(!p)return false;
    memcpy(p,text.ptr+start,n);
    result->data[*count]=(KuString){p,n,n,KU_STRING_OWNED};
  }
  ++*count;
  return true;
}
static KuArray_str ku_task_text_parts(KuTaskAdapterHostV1* host,KuString text,KuString sep,bool lines,bool chars) {
  KuArray_str result={0};
  KuTaskTextSearch search={0};
  if(lines)sep=ku_string_static((const uint8_t*)"\n",1);
  if(sep.len<=text.len && !ku_task_text_prepare(host,sep,&search))goto fail;
  for(unsigned pass=0;pass<2;pass++){
    size_t count=0,start=0;
    search.from=0;
    if(!sep.len){
      if(!chars && !ku_task_text_part(&result,&count,text,0,0))goto fail;
      while(start<text.len){
        if(ku_task_text_interrupted(host,count))goto fail;
        size_t end=start+1;
        while(end<text.len && (text.ptr[end]&0xc0)==0x80)++end;
        if(!ku_task_text_part(&result,&count,text,start,end))goto fail;
        start=end;
      }
    }else{
      int next;
      while((next=ku_task_text_next(host,text,sep,&search))>0){
        size_t end=search.from-sep.len;
        if(lines && end>start && text.ptr[end-1]=='\r')--end;
        if(!ku_task_text_part(&result,&count,text,start,end))goto fail;
        start=search.from;
      }
      if(next<0)goto fail;
    }
    if(!chars && (!lines || start<text.len) && !ku_task_text_part(&result,&count,text,start,text.len))goto fail;
    if(!pass){
      if(!count)break;
      result.data=(KuString*)__ku_task_sync_calloc(count,sizeof(KuString));
      if(!result.data)goto fail;
      result.len=result.capacity=count;
    }
  }
  free(search.prefix);
  return result;
fail:
  free(search.prefix);
  for(size_t i=0;i<result.len;++i)ku_string_drop(&result.data[i]);
  free(result.data);
  return (KuArray_str){0};
}
