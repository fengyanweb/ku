static KuString ku_array_join_str(KuArray_str parts, KuString separator) {
  size_t size = ku_size_mul(parts.len ? parts.len - 1 : 0, separator.len, "array.join");
  for (size_t i = 0; i < parts.len; ++i)
    size = ku_size_add(size, parts.data[i].len, "array.join");
  KuString out = ku_string_alloc(size);
  size_t pos = 0;
  for (size_t i = 0; i < parts.len; ++i) {
    if (i && separator.len) {
      memcpy(out.ptr + pos, separator.ptr, separator.len);
      pos += separator.len;
    }
    KuString part = parts.data[i];
    if (part.len) {
      memcpy(out.ptr + pos, part.ptr, part.len);
      pos += part.len;
    }
  }
  return out;
}
