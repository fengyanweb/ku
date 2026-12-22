/* One immutable cell shared by the service and its escaping routes. */
typedef struct {
  KuAtomicRefcount rc;
  KuPgClient *value;
} KuCell_pg_client;

static inline KuCell_pg_client *ku_cell_pg_client_new(KuPgClient *value) {
  KuCell_pg_client *cell=(KuCell_pg_client *)malloc(sizeof *cell);
  if (!cell) {
    ku_drop_pg_client(&value);
    return NULL;
  }
  ku_atomic_refcount_init(&cell->rc);
  cell->value=value;
  return cell;
}
static inline void ku_cell_pg_client_retain(KuCell_pg_client *cell) {
  if (cell) ku_refcount_retain(&cell->rc,"closure cell");
}
static inline void ku_cell_pg_client_release(KuCell_pg_client *cell) {
  if (cell && ku_refcount_release(&cell->rc,"closure cell")) {
    ku_drop_pg_client(&cell->value);
    free(cell);
  }
}

/* The standard HTTP dispatcher retains the first field via KuEnvHeader. */
typedef struct {
  KuEnvHeader header;
  KuCell_pg_client *cell;
} KuStagePgRouteEnv;

static void ku_stage_pg_capture_retain(void *opaque) {
  KuStagePgRouteEnv *env=(KuStagePgRouteEnv *)opaque;
  ku_refcount_retain(&env->header.rc,"closure");
}
static void ku_stage_pg_capture_release(void *opaque) {
  KuStagePgRouteEnv *env=(KuStagePgRouteEnv *)opaque;
  if (ku_refcount_release(&env->header.rc,"closure")) {
    ku_cell_pg_client_release(env->cell);
    free(env);
  }
}
