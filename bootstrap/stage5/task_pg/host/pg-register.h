#ifndef KU_STAGE_PG_ROUTES
#error "missing validated async route registry"
#endif
/* This profile hosts exactly one captured client per async request. */
typedef uint32_t (*KuStagePgStart)(KuTaskDriverV1 *,KuStruct___ku_http_request *,KuTaskPgCapture *,KuTaskValueV1 *);
#if defined(_MSC_VER)
#define KU_STAGE_PG_INLINE static __forceinline
#elif defined(__GNUC__) || defined(__clang__)
#define KU_STAGE_PG_INLINE static inline __attribute__((always_inline))
#else
#define KU_STAGE_PG_INLINE static inline
#endif

/* Use the ordinary HTTP group handle and driver, including the slot owner,
 * blocking pool, task rejection and cancellation paths. No secondary executor.
 * Exactly as for ordinary Task request construction, a failed start may have
 * consumed neither, one or both inputs. Release only those not moved. */
KU_STAGE_PG_INLINE uint32_t ku_stage_pg_launch(void *raw,size_t owner,void *environment,
    uint64_t deadline,KuStruct___ku_http_request *req,void **output,KuStagePgStart start) {
  KuHttpTaskRuntime *runtime=(KuHttpTaskRuntime *)raw;
  if (!runtime || !req || !output || *output || owner>=runtime->driver.workers_created)
    return KU_TASK_DRIVER_INVALID_ARGUMENT;
  KuHttpTaskHandle *handle=ku_http_task_handle_acquire(runtime,owner);
  if (!handle) {
    ku_drop_struct___ku_http_request(req);
    return KU_TASK_DRIVER_LIMIT;
  }
  KuStagePgRouteEnv *env=(KuStagePgRouteEnv *)environment;
  if (!env) {
    ku_drop_struct___ku_http_request(req);
    ku_http_task_handle_release(runtime,handle);
    return KU_TASK_DRIVER_INVALID_ARGUMENT;
  }
  env->header.retain(env);
  handle->environment=env;
  KuTaskPgCapture token={0};
  if (!ku_task_pg_capture_acquire(env->cell->value,env,deadline,&token)) {
    ku_drop_struct___ku_http_request(req);
    ku_http_task_handle_release(runtime,handle);
    return KU_TASK_DRIVER_CLOSED;
  }
  size_t previous=ku_task_driver_entry_owner;
  ku_task_driver_entry_owner=owner+1u;
  uint32_t status=start(&runtime->driver,req,&token,&handle->value);
  ku_task_pg_capture_drop(&token);
  ku_task_driver_entry_owner=previous;
  ku_drop_struct___ku_http_request(req);
  if (status!=KU_TASK_DRIVER_OK) {
    ku_http_task_handle_release(runtime,handle);
    return status;
  }
  if (handle->value.tag==KU_TASK_VALUE_INLINE_FAILED) {
    uint32_t reason=handle->value.rejection_code;
    uint32_t dropped=ku_task_value_drop(&handle->value,0u);
    ku_http_task_handle_release(runtime,handle);
    return dropped==KU_TASK_DRIVER_OK ? reason : dropped;
  }
  *output=handle;
  return KU_TASK_DRIVER_OK;
}

/* The compiler emits only the proven route set. Keep request field selection
 * separate from the opaque route environment so route caching stays unchanged. */
#define KU_STAGE_PG_DEFINE(id,mask) \
    _Static_assert((mask)>=0 && (mask)<=63,"request fields"); \
    static char ku_stage_pg_tag_##id; \
    static uint32_t ku_stage_pg_entry_##id(void *raw,size_t owner,void *env,uint64_t deadline, \
        KuStruct___ku_http_request *req,void **out) { \
      return ku_stage_pg_launch(raw,owner,env,deadline,req,out,ku_stage_pg_start_##id); \
    }
KU_STAGE_PG_ROUTES(KU_STAGE_PG_DEFINE)
#undef KU_STAGE_PG_DEFINE

static void *ku_http_async_factory(void *invoke) {
#define KU_STAGE_PG_LOOKUP(id,mask) if (invoke==&ku_stage_pg_tag_##id) return (void *)ku_stage_pg_entry_##id;
  KU_STAGE_PG_ROUTES(KU_STAGE_PG_LOOKUP)
#undef KU_STAGE_PG_LOOKUP
  return NULL;
}
static unsigned int ku_http_handler_request_fields(void *invoke) {
#define KU_STAGE_PG_FIELDS(id,mask) if (invoke==(void *)ku_stage_pg_entry_##id) return (mask);
  KU_STAGE_PG_ROUTES(KU_STAGE_PG_FIELDS)
#undef KU_STAGE_PG_FIELDS
  return 63u;
}

/* Success or failure consumes both names, never the caller's cell reference.
 * Method/path token validity and duplicates are checked by the real router. */
static bool ku_stage_pg_register_async(KuHttpServer *app,KuString method,KuString path,
    KuCell_pg_client *cell,KuStagePgStart start,unsigned int request_mask) {
  void *key=NULL;
#define KU_STAGE_PG_BIND(id,mask) if (start==ku_stage_pg_start_##id && request_mask==(mask)) key=&ku_stage_pg_tag_##id;
  KU_STAGE_PG_ROUTES(KU_STAGE_PG_BIND)
#undef KU_STAGE_PG_BIND
  KuStagePgRouteEnv *env=NULL;
  if (app && cell && cell->value && key)
    env=(KuStagePgRouteEnv *)malloc(sizeof *env);
  if (!env) {
    ku_string_drop(&method);
    ku_string_drop(&path);
    return false;
  }
  env->header.retain=ku_stage_pg_capture_retain;
  env->header.release=ku_stage_pg_capture_release;
  ku_atomic_refcount_init(&env->header.rc);
  env->cell=cell;
  ku_cell_pg_client_retain(cell);
  KuHttpServer *registered=ku_http_server_add_route(app,method,path,key,env,1,2);
  env->header.release(env);
  return registered==app;
}
#undef KU_STAGE_PG_INLINE
#undef KU_STAGE_PG_ROUTES
