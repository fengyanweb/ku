/* Scope allocation to the transforms below. Only a live Task bridge can
 * reject an allocation without exiting the process. The caller observes the
 * failure status before using any result and releases partially built owners. */
static KuString ku_task_unicode_allocate(size_t len) {
  if (!__ku_task_sync_allocation.reserve) return ku_string_alloc(len);
  if (!len) return (KuString){0};
  uint8_t* p=(uint8_t*)__ku_task_sync_malloc(len);
  return p ? (KuString){p,len,len,KU_STRING_OWNED} : (KuString){0};
}
#define ku_string_alloc(n) ku_task_unicode_allocate(n)
/* The existing Unicode routine polls every 64 scalars. Observe the active
 * Task's cancellation at the same point. Never leave a host pointer behind. */
static KU_THREAD_LOCAL const void* __ku_transform_owner;
static bool __ku_transform_interrupted(void);
#define __ku_handler_timeout_poll() (__ku_handler_timeout_poll() || __ku_transform_interrupted())
