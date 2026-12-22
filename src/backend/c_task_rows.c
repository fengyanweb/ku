/* Emitted only for Task signatures transporting two-level arrays. The outer
 * header, every row allocation and all live strings move together. As with
 * flat vector inputs, the caller guarantees readable typed storage. */
enum { KU_TASK_ROWS_INT, KU_TASK_ROWS_BOOL, KU_TASK_ROWS_STR };
typedef struct KuTaskRowSetV1 {
  const void* data;
  size_t len;
  uint32_t kind;
} KuTaskRowSetV1;

static uint32_t ku_task_row_buffer(KuTaskRowSetV1 set,size_t index,
    KuTaskAdapterBufferV1* buffer,KuTaskAdapterStringVectorV1* strings) {
  *strings=(KuTaskAdapterStringVectorV1){0};
  switch(set.kind) {
    case KU_TASK_ROWS_INT: {
      const KuArray_int* row=(const KuArray_int*)set.data+index;
      return ku_task_adapter_array_buffer(row->data,row->len,row->capacity,
          sizeof(int64_t),KU_TASK_FRAME_ALIGNOF(int64_t),buffer);
    }
    case KU_TASK_ROWS_BOOL: {
      const KuArray_bool* row=(const KuArray_bool*)set.data+index;
      return ku_task_adapter_array_buffer(row->data,row->len,row->capacity,
          sizeof(bool),KU_TASK_FRAME_ALIGNOF(bool),buffer);
    }
    case KU_TASK_ROWS_STR: {
      const KuArray_str* row=(const KuArray_str*)set.data+index;
      *strings=(KuTaskAdapterStringVectorV1){row->data,row->len};
      return ku_task_adapter_array_buffer(row->data,row->len,row->capacity,
          sizeof(KuString),KU_TASK_FRAME_ALIGNOF(KuString),buffer);
    }
    default: return KU_TASK_DRIVER_INVALID_ARGUMENT;
  }
}

/* Independently validate each extent against known headers and roots. Neither
 * pass mutates caller storage. The preliminary hosted pass has no driver yet,
 * so its inter-owner ordering check belongs to the final, budgeted pass. */
static uint32_t ku_task_rows_check(KuTaskDriverV1* driver,
    const KuTaskRowSetV1* sets,size_t set_count,
    const KuTaskAdapterStringVectorV1* vectors,size_t vector_count,
    const KuTaskAdapterBufferV1* base,size_t base_count,
    const KuTaskAdapterBufferV1* headers,size_t header_count,
    const KuTaskAdapterBufferV1* extra,size_t extra_count,size_t* charge) {
  const size_t limit=640000u; /* Same joint bound as adapter scratch. */
  size_t count=0;
  for(size_t v=0;v<vector_count;v++) {
    if(vectors[v].len>limit-count)return KU_TASK_DRIVER_LIMIT;
    count+=vectors[v].len;
  }
  for(size_t s=0;s<set_count;s++) {
    KuTaskRowSetV1 set=sets[s];
    if(set.len>limit-count)return KU_TASK_DRIVER_LIMIT;
    count+=set.len;
    for(size_t i=0;i<set.len;i++) {
      KuTaskAdapterBufferV1 row;
      KuTaskAdapterStringVectorV1 strings;
      uint32_t checked=ku_task_row_buffer(set,i,&row,&strings);
      if(checked!=KU_TASK_DRIVER_OK)return checked;
      checked=ku_task_adapter_buffer_excludes(row,headers,header_count,extra,extra_count,driver);
      if(checked!=KU_TASK_DRIVER_OK)return checked;
      for(size_t b=0;b<base_count;b++)
        if(ku_task_adapter_buffers_overlap(row,base[b]))return KU_TASK_DRIVER_INVALID_ARGUMENT;
      if(strings.len>limit-count || row.bytes>SIZE_MAX-*charge)return KU_TASK_DRIVER_LIMIT;
      count+=strings.len;
      *charge+=row.bytes;
    }
  }
  KuTaskAdapterBufferV1 local[64],*ranges=local;
  size_t at=0,scratch=0;
  uint32_t status=KU_TASK_DRIVER_OK;
  if(driver && count>64u) {
    status=ku_task_adapter_scratch(driver,count,&ranges,&scratch);
    if(status!=KU_TASK_DRIVER_OK)return status;
  }
  if(driver) {
    /* Rule out aliased inner vectors before dereferencing string metadata. */
    for(size_t s=0;s<set_count;s++) {
      for(size_t i=0;i<sets[s].len;i++) {
        KuTaskAdapterStringVectorV1 ignored;
        status=ku_task_row_buffer(sets[s],i,&ranges[at++],&ignored);
        if(status!=KU_TASK_DRIVER_OK)goto done;
      }
    }
    status=ku_task_adapter_ranges_disjoint(ranges,at);
    if(status!=KU_TASK_DRIVER_OK || at==count)goto done;
  }
  /* Share the same range table with flat string parameters. A string must
   * not own any part of a sibling vector, even one in another argument. */
  for(size_t s=0;s<=set_count;s++) {
    size_t n=s<set_count ? sets[s].len : vector_count;
    for(size_t i=0;i<n;i++) {
      KuTaskAdapterStringVectorV1 strings;
      if(s<set_count) {
        KuTaskAdapterBufferV1 ignored;
        status=ku_task_row_buffer(sets[s],i,&ignored,&strings);
        if(status!=KU_TASK_DRIVER_OK)goto done;
      } else strings=vectors[i];
      for(size_t j=0;j<strings.len;j++) {
        KuString value=strings.data[j];
        status=ku_task_adapter_string_charge(value,charge);
        if(status!=KU_TASK_DRIVER_OK)goto done;
        KuTaskAdapterBufferV1 leaf=ku_task_adapter_string_buffer(value);
        status=ku_task_adapter_buffer_excludes(leaf,headers,header_count,extra,extra_count,driver);
        if(status!=KU_TASK_DRIVER_OK)goto done;
        for(size_t b=0;b<base_count;b++) {
          if(ku_task_adapter_buffers_overlap(leaf,base[b])) {
            status=KU_TASK_DRIVER_INVALID_ARGUMENT; goto done;
          }
        }
        if(driver)ranges[at++]=leaf;
      }
    }
  }
  if(driver)status=ku_task_adapter_ranges_disjoint(ranges,at);
done:
  return scratch ? ku_task_adapter_scratch_free(driver,ranges,scratch,status) : status;
}

static uint32_t ku_task_rows_excludes(KuTaskDriverV1* driver,KuTaskRowSetV1 set,
    size_t capacity,size_t width,size_t alignment,
    const KuTaskAdapterBufferV1* extra,size_t extra_count) {
  KuTaskAdapterBufferV1 outer;
  uint32_t checked=ku_task_adapter_array_buffer(set.data,set.len,capacity,width,alignment,&outer);
  if(checked!=KU_TASK_DRIVER_OK)return checked;
  checked=ku_task_adapter_buffer_excludes(outer,NULL,0,extra,extra_count,driver);
  if(checked!=KU_TASK_DRIVER_OK)return checked;
  size_t total=outer.bytes;
  return ku_task_rows_check(driver,&set,1u,NULL,0,&outer,1u,NULL,0,extra,extra_count,&total);
}
