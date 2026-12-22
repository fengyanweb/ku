/* Emitted only for Task signatures moving more than two array levels.
 * Each set names initialized typed elements, never spare capacity. Caller
 * storage must be readable and stable, as for the flat and row adapters. */
enum { KU_TASK_LAYER_STR, @LAYER_TAGS@ };
typedef struct KuTaskLayerSetV1 {
  const void* data;
  size_t len;
  uint32_t kind;
} KuTaskLayerSetV1;

typedef struct KuTaskLayerCheckV1 {
  KuTaskDriverV1* driver;
  const KuTaskAdapterBufferV1 *base,*headers,*extra;
  size_t base_count,header_count,extra_count;
  KuTaskAdapterBufferV1* ranges;
  size_t capacity,used,next,bytes;
} KuTaskLayerCheckV1;

/* Include the entire prefix in each disjointness check. No deeper header is
 * read until its containing allocation has been checked in the previous
 * pass. The preliminary hosted pass (no driver) defers inter-owner sorting
 * to the budgeted pass, as for rows. No pass consumes the input. */
static uint32_t ku_task_layers_visit(KuTaskLayerCheckV1* state, KuTaskLayerSetV1 set,
    unsigned remaining) {
  if (!remaining) {
    if (set.len>640000u-state->next) return KU_TASK_DRIVER_LIMIT;
    state->next+=set.len;
    return KU_TASK_DRIVER_OK;
  }
  for (size_t index=0;index<set.len;index++) {
    if (state->used>=state->capacity) return KU_TASK_DRIVER_INVALID_ARGUMENT;
    KuTaskAdapterBufferV1 buffer;
    KuTaskLayerSetV1 child={0};
    uint32_t status;
    switch (set.kind) {
      case KU_TASK_LAYER_STR: {
        KuString value=((const KuString*)set.data)[index];
        status=ku_task_adapter_string_charge(value,&state->bytes);
        if (status!=KU_TASK_DRIVER_OK) return status;
        buffer=ku_task_adapter_string_buffer(value);
        break;
      }
@LAYER_CASES@
      default: return KU_TASK_DRIVER_INVALID_ARGUMENT;
    }
    status=ku_task_adapter_buffer_excludes(buffer,state->headers,state->header_count,
        state->extra,state->extra_count,state->driver);
    if (status!=KU_TASK_DRIVER_OK) return status;
    for (size_t b=0;b<state->base_count;b++)
      if (ku_task_adapter_buffers_overlap(buffer,state->base[b])) return KU_TASK_DRIVER_INVALID_ARGUMENT;
    if (set.kind!=KU_TASK_LAYER_STR) {
      if (buffer.bytes>SIZE_MAX-state->bytes) return KU_TASK_DRIVER_LIMIT;
      state->bytes+=buffer.bytes;
    }
    if (state->driver) state->ranges[state->used]=buffer;
    state->used++;
    if (child.len) {
      status=ku_task_layers_visit(state,child,remaining-1u);
      if (status!=KU_TASK_DRIVER_OK) return status;
    }
  }
  return KU_TASK_DRIVER_OK;
}

static uint32_t ku_task_layers_check(KuTaskDriverV1* driver,
    const KuTaskLayerSetV1* sets,size_t set_count,
    const KuTaskAdapterStringVectorV1* vectors,size_t vector_count,
    const KuTaskAdapterBufferV1* base,size_t base_count,
    const KuTaskAdapterBufferV1* headers,size_t header_count,
    const KuTaskAdapterBufferV1* extra,size_t extra_count,size_t* charge) {
  KuTaskAdapterBufferV1 local[64];
  size_t count=0;
  for (unsigned level=0;level<=@MAX_DEPTH@u;level++) {
    KuTaskLayerCheckV1 state={driver,base,headers,extra,base_count,header_count,
        extra_count,local,count,0,0,*charge};
    size_t scratch=0;
    uint32_t status=KU_TASK_DRIVER_OK;
    if (driver && count>64u) {
      status=ku_task_adapter_scratch(driver,count,&state.ranges,&scratch);
      if (status!=KU_TASK_DRIVER_OK) return status;
    }
    for (size_t s=0;s<set_count && status==KU_TASK_DRIVER_OK;s++)
      status=ku_task_layers_visit(&state,sets[s],level);
    for (size_t v=0;v<vector_count && status==KU_TASK_DRIVER_OK;v++)
      status=ku_task_layers_visit(&state,(KuTaskLayerSetV1){vectors[v].data,vectors[v].len,KU_TASK_LAYER_STR},level);
    if (status==KU_TASK_DRIVER_OK && state.used!=count)
      status=KU_TASK_DRIVER_INVALID_ARGUMENT;
    if (driver && status==KU_TASK_DRIVER_OK)
      status=ku_task_adapter_ranges_disjoint(state.ranges,count);
    if (scratch) status=ku_task_adapter_scratch_free(driver,state.ranges,scratch,status);
    if (status!=KU_TASK_DRIVER_OK) return status;
    if (!state.next) {
      *charge=state.bytes;
      return KU_TASK_DRIVER_OK;
    }
    if (state.next>640000u-count) return KU_TASK_DRIVER_LIMIT;
    count+=state.next;
  }
  return KU_TASK_DRIVER_LIMIT;
}

static uint32_t ku_task_layers_excludes(KuTaskDriverV1* driver,KuTaskLayerSetV1 set,
    size_t capacity,size_t width,size_t alignment,
    const KuTaskAdapterBufferV1* extra,size_t extra_count) {
  KuTaskAdapterBufferV1 outer;
  uint32_t status=ku_task_adapter_array_buffer(set.data,set.len,capacity,width,alignment,&outer);
  if (status!=KU_TASK_DRIVER_OK) return status;
  status=ku_task_adapter_buffer_excludes(outer,NULL,0,extra,extra_count,driver);
  if (status!=KU_TASK_DRIVER_OK) return status;
  size_t bytes=outer.bytes;
  return ku_task_layers_check(driver,&set,1u,NULL,0,&outer,1u,NULL,0,extra,extra_count,&bytes);
}
