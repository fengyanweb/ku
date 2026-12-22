/* Linear byte matcher. UTF-8 separator boundaries are scalar boundaries.
 * Every scratch and output allocation is charged before use. */
typedef struct { size_t* prefix; size_t from; } KuTaskTextSearch;
static bool ku_task_text_interrupted(KuTaskAdapterHostV1* host,size_t offset) {
  return !(offset & 1023u) && host && ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE;
}
static bool ku_task_text_prepare(KuTaskAdapterHostV1* host, KuString sep,KuTaskTextSearch* s) {
  if(sep.len<=1)return true;
  if(sep.len>SIZE_MAX/sizeof(size_t)) {
    __ku_task_sync_allocation.status=KU_TASK_DRIVER_LIMIT;
    return false;
  }
  s->prefix=(size_t*)__ku_task_sync_malloc(sep.len*sizeof(size_t));
  if(!s->prefix)return false;
  s->prefix[0]=0;
  for(size_t i=1,k=0;i<sep.len;i++) {
    if(ku_task_text_interrupted(host,i))return false;
    while(k && sep.ptr[k]!=sep.ptr[i])k=s->prefix[k-1];
    if(sep.ptr[k]==sep.ptr[i])++k;
    s->prefix[i]=k;
  }
  return true;
}
static int ku_task_text_next(KuTaskAdapterHostV1* host,KuString text,KuString sep,KuTaskTextSearch* s) {
  if(sep.len>text.len-s->from)return 0;
  for(size_t i=s->from,k=0;i<text.len;i++) {
    if(ku_task_text_interrupted(host,i))return -1;
    while(k && sep.ptr[k]!=text.ptr[i])k=s->prefix[k-1];
    if(sep.ptr[k]==text.ptr[i])++k;
    if(k==sep.len){s->from=i+1;return 1;}
  }
  return 0;
}
static int64_t ku_task_text_index(KuTaskAdapterHostV1* host,KuString text,KuString sep) {
  if(!sep.len)return 0;
  if(sep.len>text.len)return -1;
  KuTaskTextSearch search={0};
  int64_t result=-1;
  if(ku_task_text_prepare(host,sep,&search) && ku_task_text_next(host,text,sep,&search)>0)
    result=(int64_t)ku_string_char_len(ku_string_static(text.ptr,search.from-sep.len));
  free(search.prefix);
  return result;
}
