/* The sync error mailbox may outlive this call. Every message here is a
 * string literal, never a pointer into the borrowed array or a stack buffer. */
static KuString ku_array_join_tagged_error(const char* message) {
  __ku_sync_raise_http_json((const uint8_t*)message, strlen(message));
  return (KuString){0};
}

static KuString ku_array_join_tagged(KuArray_kuvalue parts, KuString separator) {
  const size_t gaps = parts.len ? parts.len - 1 : 0;
  if (gaps && separator.len > SIZE_MAX / gaps)
    return ku_array_join_tagged_error("array.join result too large");
  size_t size = gaps * separator.len;
  /* Validate before allocating. The mapper has finished, and the borrowed
   * elements remain live and unchanged through both passes. */
  for (size_t i = 0; i < parts.len; ++i) {
    if (!(i & 63u) && __ku_handler_timeout_poll()) return (KuString){0};
    const KuValue* part = &parts.data[i];
    switch (part->tag) {
      case KU_STR: break;
      case KU_NULL: return ku_array_join_tagged_error("type error: expected str but got null");
      case KU_INT: return ku_array_join_tagged_error("type error: expected str but got int");
      case KU_FLOAT: return ku_array_join_tagged_error("type error: expected str but got float");
      case KU_BOOL: return ku_array_join_tagged_error("type error: expected str but got bool");
      case KU_ARRAY: return ku_array_join_tagged_error("type error: expected str but got array");
      case KU_OBJECT: return ku_array_join_tagged_error("type error: expected str but got object");
      case KU_FUNCTION: return ku_array_join_tagged_error("type error: expected str but got function");
      default: return ku_array_join_tagged_error("type error: expected str");
    }
    if (part->as.s.len > SIZE_MAX - size)
      return ku_array_join_tagged_error("array.join result too large");
    size += part->as.s.len;
  }
  if (!size) return (KuString){0};
  /* Same allocation shape as ku_string_alloc, inside the SyncCall reserve
   * hooks when active. Report OOM through structured cleanup instead of exit. */
  uint8_t* data = (uint8_t*)malloc(size);
  if (!data) return ku_array_join_tagged_error("out of memory");
  KuString result = { data, size, size, KU_STRING_OWNED };
  size_t pos = 0;
  for (size_t i = 0; i < parts.len; ++i) {
    if (!(i & 63u) && __ku_handler_timeout_poll()) {
      ku_string_drop(&result);
      return (KuString){0};
    }
    if (i && separator.len) {
      memcpy(data + pos, separator.ptr, separator.len);
      pos += separator.len;
    }
    KuString part = parts.data[i].as.s;
    if (part.len) {
      memcpy(data + pos, part.ptr, part.len);
      pos += part.len;
    }
  }
  return result;
}
